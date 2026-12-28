## 2026-12-28T10:32:32Z — Bronnikov Aleksandr

phase: -
decision: Shift+F10 is a row key: it acts only when the playlist or library is focused
why: The task says 'in the focused list'; Del and Q work the same way
evidence: inferred: PLAYLIST_BINDINGS are consumed only with rows focus
result: open

## 2026-12-28T10:32:32Z — Bronnikov Aleksandr

phase: -
decision: A menu opened by the keyboard blocks shortcuts and moves the focus among its entries itself; mouse menus stay as they are
why: egui's own arrow navigation does not enter the menu
evidence: measured: throwaway egui 0.36.2 crate, no entry got focus from arrows; with request_focus arrows and Enter hit the right entry
result: open

## 2026-12-28T10:32:32Z — Bronnikov Aleksandr

phase: -
decision: The keyboard menu hangs on the resting rect of the cursor row, and the row is resolved when the panel draws
why: Effects and the pointer must not change the target
evidence: measured: Popup anchor(rect) opens without a pointer and flips above when there is no room below
result: open

