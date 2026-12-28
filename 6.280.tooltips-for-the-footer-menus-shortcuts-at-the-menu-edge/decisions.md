## 2026-12-28T20:37:48Z — Bronnikov Aleksandr

phase: -
decision: The tree's File info entry shows no key
why: Alt+3 with the tree focused opens the playlist's track, so the old text named a wrong key
evidence: inferred: tree_key returns None for FileInfo and Action::FileInfo uses the playlist row
result: open

## 2026-12-28T20:37:48Z — Bronnikov Aleksandr

phase: -
decision: Menu keys use the entry's own text colour, not a dimmed one
why: A dimmed key is not guaranteed readable on hovered and chosen entries in every palette
evidence: inferred: egui shortcut_text uses the weak colour
result: open

