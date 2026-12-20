## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: whole-tree cargo fmt is its own first commit and slice; CI adds rustfmt component and cargo fmt --check
why: cargo fmt --check reports diffs in nearly all 55 .rs files; any other order conflicts with every slice
evidence: measured: cargo fmt --check on 929ab2b
result: open

## 2026-12-20T11:12:23Z — Bronnikov Aleksandr

phase: -
decision: Playlist::click takes a pure ClickMods { ctrl, shift } struct defined in src/playlist.rs, not egui::Modifiers
why: src/playlist.rs has no egui dependency and is unit-tested without egui; a two-field struct avoids swapping two bool arguments
evidence: measured: src/playlist.rs imports only std, rand, serde, crate::library::Track
result: open

