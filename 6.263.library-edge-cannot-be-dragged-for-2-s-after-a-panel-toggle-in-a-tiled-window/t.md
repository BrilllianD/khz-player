# Library edge cannot be dragged for 2 s after a panel toggle in a tiled window

Found in the review of 233 (by reading, not run). `resize_window` starts the settling wait on every panel toggle, and the library width is pinned while it runs, so in a tile the edge does not follow the mouse for up to 2 s. Nothing wrong is saved.
- Where: src/app/mod.rs `resize_window`, src/ui/mod.rs (pinned library width).
- Done when: the library is pinned only after a start and a zoom change, not after a toggle, and the test panel_toggle_keeps_saved_size still passes.
