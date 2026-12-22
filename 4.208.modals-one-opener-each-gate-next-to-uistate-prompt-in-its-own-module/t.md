# Modals: one opener each, gate next to UiState, prompt in its own module

Settings opens by an Action and by a direct field write, jobs by three direct writes, and the
open state is a bool for two modals and an Option for four (AY14). `modal_open` lives in
app/downloads.rs, so a new modal missing from it leaks shortcuts (AY15). The prompt dialog and
its `PromptKind` routing live in the layout root (AY16).

- Strength: Strong (AY14), Worth exploring (AY16)
- Where: `src/ui/main_panel.rs:69,82`, `src/ui/playlist_panel.rs:466,663`,
  `src/app/mod.rs:436,504,531`, `src/app/downloads.rs:357`, `src/ui/mod.rs:187-258`
- Done when: each modal has one opener and `grep -n "settings_open = true\|jobs_open = true"
  src/ui` finds nothing; `modal_open` sits next to `UiState` with a test that fails for an
  ignored modal field; `src/ui/mod.rs` has no `PromptKind` match.
