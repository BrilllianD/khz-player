## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: library views land before multi-select (177); view model is pure src/library/views.rs (Node tree + loose tracks), LibraryView/TrackSort enums in src/config.rs
why: selection is written once over the generic row list instead of being rewritten for four views; pure model is unit-testable without egui
evidence: inferred: src/ui/library_panel.rs Row/Cache are Artist>Album specific (lines 239-300)
result: open

