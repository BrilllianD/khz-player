# Library panel: search keeps the old offset, groups have no key

🟡 The library search keeps the old scroll offset. `scroll_to` is set only when the view changes. After scrolling far down, a typed query keeps the offset, which egui then clamps to the shorter result, so the panel shows the end of the hits and not the first ones.

🟡 A library group cannot be opened or closed from the keyboard. The tree keys move the cursor, select, append and enqueue, but none opens a group, and Enter on a closed group appends all its tracks. The README says the arrows drive the tree, yet a keyboard user sees only the top level unless a search opens the groups.

- Where: src/ui/library_panel.rs:172-174; src/app/ui_state.rs:202-214, src/ui/library_panel.rs:276-303
- Done when:
  - a test scrolls the tree down, sets a query with more hits than fit, and finds the first hit in view.
  - a key (for example Right and Left) opens and closes the group under the cursor, is listed in the README, and a test covers it.
