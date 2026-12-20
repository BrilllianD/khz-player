## 2026-12-20T13:27:59Z — Bronnikov Aleksandr

Slice 15 task 1 (bb31942): Ctrl+F library search focus, Ctrl+PgDn/PgUp playlist wrap, Tab key-nav gate in shortcuts::frame_actions, jump dialog PgUp/PgDn + Ctrl+Home/End, README. Library tree cursor stays for slice 17. Gates green: fmt, cargo test (633), clippy default and no-default-features.

## 2026-12-20T13:31:09Z — Bronnikov Aleksandr

on it

## 2026-12-20T13:34:07Z — Bronnikov Aleksandr

Slice 15 Task 2 done in bfcd413: committed tests in src/shortcuts.rs prove no global key fires while a TextEdit or Tab focus holds the keyboard (no_key_fires_in_text_field, tab_focus_holds_keys_until_click, clicked_button_gives_focus_back, modal_suspends_and_clears_key_nav, keys_allowed_table). Both planted defects go red; the gate is green (cargo test 648 passed, clippy both ways, fmt). Task stays open for slice 17b (library tree cursor).

## 2026-12-20T14:44:28Z — Bronnikov Aleksandr

Slice 17b task 1 landed: clicking the library panel focuses the tree (accent border), Up/Down/PgUp/PgDn/Home/End move its cursor with Shift extending, Ctrl+A selects visible lines, Enter appends the selection (no play), Q enqueues, Delete and Ctrl+Up/Down are swallowed, and the tree scrolls the cursor into view. README lists the keys. Task 2 adds the key-routing guard tests.

## 2026-12-20T14:50:42Z — Bronnikov Aleksandr

6334756: routing tests pin that tree focus swallows Delete and Ctrl+Up/Down and turns Up/Down into tree cursor keys, never playlist edits or volume; cursor, Enter, Ctrl+A, Q and README landed in 05500df

## 2026-12-20T14:56:01Z — Bronnikov Aleksandr

1d01961: fix wave slice 17b F1 — App::logic refreshes the tree cache before applying a tree key, so Enter/Q after a rescan cannot append shifted indices; test stale_tree_cache_does_not_add_a_wrong_track_after_rescan.

