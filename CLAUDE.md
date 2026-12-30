# khz-player

Winamp-classic style music player in Rust. Design: `docs/design.md`.

Before committing: `cargo test && cargo clippy --all-targets -- -D warnings`.

Changes in `scripts/`, `packaging/` or `contrib/` also run `node --test contrib/omarchy-plugin/tests/`
and `scripts/package-guard-test.sh` (needs `appstreamcli`).

Changes in `src/ytdlp_plugin.py` also run `scripts/ytdlp-plugin-test.py` (needs `yt-dlp`), and a real
download from the site: a simulated one does not show dead file links.

Knowledge base: /mem/projects/khz-player/README.md

## Tasks (yman)

Tasks: yman (`.yman/`), no TODO or PLAN files; commands and protocol: `yman guide` or the `yman` skill.

- Never `yman edit` or `-e` (opens an editor); change a body with `yman set <id> --body "..."`.
