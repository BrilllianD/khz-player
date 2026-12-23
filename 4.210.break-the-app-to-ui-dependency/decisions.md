## 2026-12-23T02:25:25Z — Bronnikov Aleksandr

phase: -
decision: Minimal 210 (D22): ScrollMode, TreeKey, tree_key and Act move to src/app/ui_state.rs; apply becomes App::apply_library_act; key_tree becomes Cache::key_fresh(&mut self, library, generation, query, cfg: &Config, k); App::logic per-key body extracted to App::route_key. Cache, Spec, refresh, key stay in ui
why: The Done-when grep allows UiState field types; method calls on the Cache field name no ui path, and moving Cache would drag library_select, search, lib.rs and benches (W 6)
evidence: measured: grep -rn 'crate::ui::\|ui::library_panel' src/app at HEAD 5a69131 shows non-test hits only in mod.rs:24,774-824, events.rs:6 and ui_state.rs field types
result: open

