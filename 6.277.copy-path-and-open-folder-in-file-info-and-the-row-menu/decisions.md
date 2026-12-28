## 2026-12-28T20:37:48Z — Bronnikov Aleksandr

phase: -
decision: A path that is not valid UTF-8 is not copied; a message says so
why: A lossy copy would name a file that does not exist
evidence: inferred: egui copy_text takes a String
result: open

## 2026-12-28T20:37:48Z — Bronnikov Aleksandr

phase: -
decision: A failed exit of the opener gives a message only within 10 seconds of its start
why: xdg-open can run until the file manager closes, and closing it must not raise an error
evidence: guess: the limit itself is not measured
result: open

## 2026-12-28T20:37:48Z — Bronnikov Aleksandr

phase: -
decision: Open folder closes File info; Copy path keeps it open and reads Copied
why: Messages lie under dialogs
evidence: inferred: layer order in src/ui/mod.rs
result: open

