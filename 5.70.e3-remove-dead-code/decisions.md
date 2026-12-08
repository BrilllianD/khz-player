## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Drop window.x, window.y and version from Config but accept them as legacy keys that load silently; toast() stays warn for failures and a new App::notice logs info for non-failure toasts
why: Old config.toml files carry these keys and unknown keys raise a toast; 'always warns' read as info toasts logged at warn level
evidence: inferred: src/config.rs:354 schema drives unknown_keys; src/app/events.rs:183 'Audio output restored' goes through toast
result: open

## 2026-12-08T21:28:10Z — Bronnikov Aleksandr

phase: -
decision: Legacy keys version, window.x, window.y: a LEGACY_KEYS list in src/config.rs filters them out of the unknown-key report in Config::load_from; no placeholder serde fields
why: serde already ignores unknown fields on parse and the struct no longer serializes them, so only the report needs the exception; placeholder fields would keep dead code alive
evidence: inferred: Config has no deny_unknown_fields (src/config.rs:123-125); unknown_keys feeds only the message (src/config.rs:271,281)
result: open

