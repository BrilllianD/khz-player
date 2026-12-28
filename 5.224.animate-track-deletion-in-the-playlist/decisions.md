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

## 2026-12-28T10:07:20Z — Bronnikov Aleksandr

phase: design
decision: All removals from the shown list animate (Del, crop, clear, missing files, duplicates); replaces the decision that only Del does. Many rows removed above the view: new rows brighten in place instead of sliding
why: User chose all removals; a slide over many views in 150 ms is unreadable
evidence: inferred: user answer 'all removals', relayed by the coordinator; geometry of base > height + row_h, not prototyped
result: open

## 2026-12-28T10:07:20Z — Bronnikov Aleksandr

phase: design
decision: Switch row_effects (Settings, Appearance, 'Playlist row effects'), default on, covers row removal and the magnifier; replaces the decision to have no setting
why: User asked for a setting; one switch read in the panel stays valid if the magnifier is reverted
evidence: inferred: user answer 'add the setting', relayed by the coordinator
result: open

