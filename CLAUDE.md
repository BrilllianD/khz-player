# khz-player

Winamp-classic style music player in Rust. Design: `docs/design.md`.

Before committing: `cargo test && cargo clippy --all-targets -- -D warnings`.

Knowledge base: ~/mem/projects/khz-player/README.md

## Tasks (yman)

Tasks: yman (`.yman/`), no TODO or PLAN files; commands and protocol: `yman guide` or the `yman` skill.

- Never `yman edit` or `-e` (opens an editor); change a body with `yman set <id> --body "..."`.
