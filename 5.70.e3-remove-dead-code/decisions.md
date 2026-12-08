## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Drop window.x, window.y and version from Config but accept them as legacy keys that load silently; toast() stays warn for failures and a new App::notice logs info for non-failure toasts
why: Old config.toml files carry these keys and unknown keys raise a toast; 'always warns' read as info toasts logged at warn level
evidence: inferred: src/config.rs:354 schema drives unknown_keys; src/app/events.rs:183 'Audio output restored' goes through toast
result: open

