## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: UiState lands right after the whole-tree fmt commit, moved fields keep their names under app.ui
why: most UI slices touch the moved fields; doing it first avoids rewriting new UI state later
evidence: inferred: map overlap list, src/app/mod.rs:161-192
result: open

## 2026-12-20T11:06:01Z — Bronnikov Aleksandr

phase: -
decision: UiState moves 17 fields (cover_tex, info_cover, seek_drag, marquee_start, library_search, library_cache, prompt_keep_video, jobs_open, prompt, confirm, settings_open, jump, info, toasts, scroll_to, playlist_focus, playlist_page_rows); theme, spectrum, cover, builtin/user_presets, last_frame, zoom_pending, zoom_settle stay on App
why: staying fields are written by app logic (theme watcher, audio rate change, cover worker, preset persistence, frame timing, window settle in persist.rs); moved ones are widget/view state; Prompt/Confirm/JumpState types stay in app/mod.rs to avoid import churn
evidence: inferred: rg of self./app. field uses in src/app and src/ui
result: open

