## 2026-12-20T11:15:57Z — Bronnikov Aleksandr

phase: -
decision: EQ keyboard reach (Q10): Tab/Shift+Tab focus is kept (key-nav mode) and global keys are suspended while a Tab-focused widget holds focus; a pointer press, Escape or loss of focus ends it. No EQ-specific code.
why: shortcuts_allowed surrenders every non-text focus each frame, so egui focus traversal cannot reach EQ sliders today; restricting the kept focus to EQ ids would make the Tab chain through the main panel unreachable
evidence: measured: src/app/mod.rs shortcuts_allowed surrenders focus; egui 0.36.2 memory/mod.rs Focus::begin_pass handles Tab/arrows/Escape, slider.rs locks vertical arrows when focused
result: open

## 2026-12-20T11:15:57Z — Bronnikov Aleksandr

phase: -
decision: Ctrl+PgDn/Ctrl+PgUp wrap around the playlist list (last to first and back), one step per press, no repeat
why: browser tab convention; Action::repeats unchanged keeps toggles one-shot
evidence: inferred: Chrome/Firefox Ctrl+PgDn wraps
result: open

## 2026-12-20T11:15:57Z — Bronnikov Aleksandr

phase: -
decision: Jump dialog: PgUp/PgDn page the hit list; first/last hit on Ctrl+Home/Ctrl+End, plain Home/End stay with the query caret
why: the query TextEdit holds focus in the dialog; consuming plain Home/End would break caret movement while typing
evidence: measured: src/ui/jump_dialog.rs consumes keys before Modal::show while the query TextEdit has focus
result: open

## 2026-12-20T11:31:48Z — Bronnikov Aleksandr

phase: -
decision: Library tree keys are routed in App::logic (frame_actions loop) through library_panel::tree_key, not inside App::dispatch
why: dispatch is also called by main-panel buttons and MPRIS; only key presses must reach the tree, and dispatch stays unchanged
evidence: inferred: src/ui/main_panel.rs calls app.dispatch for buttons
result: open

## 2026-12-20T11:31:48Z — Bronnikov Aleksandr

phase: -
decision: Enter in the focused library tree appends the selection to the active playlist, also for a single track (never replaces or plays); empty selection does nothing
why: user answer Q12: Enter on a multi-selection appends only; one rule for one and many rows is predictable, mouse double click keeps play
evidence: inferred: outline User answers 2026-12-20
result: open

## 2026-12-20T11:31:48Z — Bronnikov Aleksandr

phase: -
decision: Library tree focus: UiState.library_focus set by a press inside the library panel rect, mutually exclusive with playlist_focus; UiState::rows_focus() = playlist_focus || library_focus feeds frame_actions
why: reuses PLAYLIST_BINDINGS without touching shortcuts.rs (C5)
evidence: inferred: src/ui/mod.rs playlist_focus press handling
result: open

## 2026-12-20T14:44:41Z — Bronnikov Aleksandr

phase: -
decision: Renamed Cache::view() to built_view() before adding the tree scroll field Cache.view: Option<(f32, f32)>, so cache.view and cache.view() cannot mean different things
why: Main-agent ruling on slice 17b review finding F3; the method returns the LibraryView the tree was built for, the new field is a scroll offset
evidence: inferred: src/ui/library_panel.rs Cache::built_view, key and resolves call sites
result: open

