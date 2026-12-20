## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: UiState lands right after the whole-tree fmt commit, moved fields keep their names under app.ui
why: most UI slices touch the moved fields; doing it first avoids rewriting new UI state later
evidence: inferred: map overlap list, src/app/mod.rs:161-192
result: open

