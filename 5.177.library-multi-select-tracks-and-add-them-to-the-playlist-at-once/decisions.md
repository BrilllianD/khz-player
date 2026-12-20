## 2026-12-20T11:29:06Z — Bronnikov Aleksandr

phase: -
decision: Library selection keyed by group node id or track index, stored in the panel Cache, cleared only on a library generation change; expansion walks the full tree in display order
why: Arena indices change on every rebuild; walking the tree gives display order independent of selection order (C8)
evidence: inferred: slice-16 plan fixes Row::Group(arena idx) and C7 stable ids
result: open

## 2026-12-20T11:29:06Z — Bronnikov Aleksandr

phase: -
decision: Plain click on a row of a multi-selection keeps the replaced set; a following double click restores it and appends the whole selection
why: The first click of a double click would otherwise collapse the selection before the double click is seen
evidence: inferred: egui reports clicked() on the first click, double_clicked() on the second; playlist_panel rows uses the same order
result: open

## 2026-12-20T11:29:06Z — Bronnikov Aleksandr

phase: -
decision: Enqueue of library tracks is refused (toast, nothing appended) when another playlist is playing
why: Matches enqueue_row and queue_refused; appending unqueued rows would surprise
evidence: inferred: src/app/playlists.rs enqueue_row
result: open

## 2026-12-20T14:22:55Z — Bronnikov Aleksandr

phase: -
decision: Pin the tree double-click ordering with a headless egui test instead of hand check 8
why: No display is available for the hand check; the test drives real pointer events through tree and goes red when clicked is checked before double_clicked
evidence: measured: cargo test --lib ui::library_panel::tests::double_click_appends_the_collapsed_selection
result: open

