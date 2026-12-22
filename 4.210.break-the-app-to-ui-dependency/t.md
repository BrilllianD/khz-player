# Break the app-to-ui dependency

`App::logic` calls `ui::library_panel::tree_key`, `refresh`, `key` and `apply`, and `UiState` is
typed with `library_panel::Cache`, `cover::CoverTexture` and `ScrollMode`, so `app` cannot be
built or tested without the egui panel modules (AY17).

- Strength: Worth exploring
- Where: `src/app/mod.rs:613-663`, `src/app/ui_state.rs:9,20`
- Done when: `grep -rn "crate::ui::\|ui::library_panel" src/app --include=*.rs` outside tests
  returns only `UiState` field types, or nothing.
