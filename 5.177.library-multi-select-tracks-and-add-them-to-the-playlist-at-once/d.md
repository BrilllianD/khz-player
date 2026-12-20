## 2026-12-20T14:15:53Z — Bronnikov Aleksandr

Slice 17a Task 1 implementing: selection model, tree clicks, Add/Enqueue on the selection.

## 2026-12-20T14:23:00Z — Bronnikov Aleksandr

Task 1 done in 45a63c5: selection model (Key/Selection), Ctrl/Shift/plain clicks, selection drawing, row context menus with Add/Enqueue/Play selection, double-click append, App::enqueue_library_tracks. Task 2 (tests only) still owns the close.

## 2026-12-20T14:28:59Z — Bronnikov Aleksandr

Slice 17a Task 2 landed (763f998): tests pin that a mixed selection adds in display order, each track once, and survives a view switch. Not closing: the ticket also asks for keyboard selection (cursor keys, Ctrl+A, Enter, Q), which slice-17a plans as Slice 17b.

## 2026-12-20T14:37:43Z — Bronnikov Aleksandr

Fix wave from slice 17a review: F1 group selection keys now carry the LibraryView, so identical C7 ids in another view do not select the wrong node (92f2a0a). F2 multi labels and the double-click decision count only keys that resolve in the current tree, so a lone visible selected track plays instead of appending. Slice 17b interfaces (line_keys, set_cursor, select_all, tracks, Selection::len) unchanged; Key::Group gained the view tag.

## 2026-12-20T14:44:33Z — Bronnikov Aleksandr

Slice 17b task 1: the library selection now adds with Enter and enqueues with Q from the tree, Ctrl+A selects every visible line; Task 2 adds the routing tests and closes both tasks.

## 2026-12-20T14:50:47Z — Bronnikov Aleksandr

6334756: keyboard half of multi-select finished in 05500df and pinned by the tree-focus routing tests; clicks and add/enqueue landed in slice 17a

