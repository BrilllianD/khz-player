## 2026-12-28T09:55:45Z — Bronnikov Aleksandr

phase: design
decision: Only Del and Remove selected animate; crop, Clear, missing files and duplicates remove at once
why: Bulk commands replace most of the view and missing files report at any moment
evidence: inferred: remove_selected is the only path shared by Del and both Remove selected menus
result: open

## 2026-12-28T09:55:45Z — Bronnikov Aleksandr

phase: design
decision: No reduced-motion setting; effects last 150 ms
why: No such setting exists in the app and a new one needs a reason; the magnifier can be reverted as a whole
evidence: inferred: no reduced-motion hit in src/
result: open

