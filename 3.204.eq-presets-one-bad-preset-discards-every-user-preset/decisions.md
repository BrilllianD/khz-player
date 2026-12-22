## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: A partial preset load sets the file aside and immediately writes the good presets back with save_user_to
why: otherwise the good presets live only in .broken and are lost at the next start unless the user saves a preset
evidence: inferred: set_aside renames (src/config.rs:628); load_user_from returns no file write
result: open

