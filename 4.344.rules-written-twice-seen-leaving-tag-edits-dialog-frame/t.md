# Rules written twice: "seen leaving", tag edits, dialog frame

🟡 The "seen leaving" rule is written twice. "a path is no longer known to have left when something is found at it, under it or above it" is coded in `Pending::note_found` and again in `Changes::extend`, over different collections. The watcher also borrows `under_root`, `missing`, `leads_above` and `folders_above` from the scanner. This rule decides which library rows are deleted, and a correction in one copy leaves the other wrong, which costs locality. `find_paths` checks again that a path is missing before a row is deleted, so a difference between the copies would mostly cost a late update, not lost rows.

🟡 The rule from typed text to tag changes exists twice. both dialogs have their own `edit_of` with the same trim, Keep, Clear and Set rule, the same year range and the same message text. The cost is locality: a changed limit or wording must be made in two places, and although each copy's own test pins the limit and the message, nothing points to the other copy.

🟡 The dialog frame is copied into every dialog. the modal, width clamp, title, scroll area and close check are written out in each dialog, including one workaround for growing bodies with the same comment in four files. Two dialogs compute the width by hand while the others call `settings::room`, and dialogs import parts from each other (`settings::room`, `confirm_dialog::warn_button`, `jobs_dialog::tools_ui`, `playlist_panel::scale_style`). The cost is locality: a fix for low or narrow windows has to be made, and checked, once per dialog. Title, scroll body and room are already shared helpers, and the dialogs differ on purpose in height, stages and dismissal. The sure gain is one helper for the scroll area and a neutral home for the shared parts.

- Strength: Worth exploring (The "seen leaving" rule is written twice); Strong (The rule from typed text to tag changes exists twice); Worth exploring (The dialog frame is copied into every dialog)
- Where: src/library_watch.rs:250, src/library/scanner.rs:62, src/library_watch.rs:22; src/ui/info_dialog.rs:106, src/ui/tag_dialog.rs:134; src/ui/about_dialog.rs:22, src/ui/settings.rs:279, src/ui/info_dialog.rs:218, src/ui/jobs_dialog.rs:45, src/ui/tag_dialog.rs:390, src/ui/settings.rs:140
- Done when:
  - one type owns the rule and both the watcher and the merge of waiting requests call it.
  - a search for `Year must be a number` finds one place outside the tests.
  - the comment "Without it the body gets the height of the last frame" stands in one file, and no dialog imports a layout helper from another dialog.
