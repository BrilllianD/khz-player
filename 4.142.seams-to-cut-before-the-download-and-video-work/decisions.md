## 2026-12-20T11:05:45Z — Bronnikov Aleksandr

phase: -
decision: Shared private: AudioHandle gains narrow setters/getters (set_volume, set_balance, set_sleep_gain, set_eq, set_replay_gain(mode,preamp,untagged), out_rate, device_lost); RG_* codes re-exported as crate::audio::RG_*, rg_mode_code stays in src/app/playback.rs
why: Smallest change that hides Shared; keeps the config-to-code mapping and its test where they are
evidence: inferred: 13 sites outside src/audio in eq.rs, events.rs, playback.rs, app/mod.rs
result: open

## 2026-12-20T11:13:03Z — Bronnikov Aleksandr

phase: -
decision: Slice 12 cover pipeline: one lookup thread (events.rs cover_worker, sole art::find call) serves two slots, Now and Info, coalescing the last request per slot; CoverTexture becomes decode-only (sync_track removed); staleness is one per-slot generation check (CoverGens::is_current) for both covers
why: the now-playing cover path is needed by MPRIS, notifications and clear_cache, so the lookup cannot move into the UI texture; routing the info dialog through the app worker is the smallest way to one call site
evidence: inferred: src/app/events.rs request_cover/handle_cover_events/on_cover_ready, src/ui/cover.rs sync_with, src/ui/settings.rs clear_cache(app.cover)
result: open

## 2026-12-20T11:13:37Z — Bronnikov Aleksandr

phase: -
decision: Slice 13 key check is a source-scan test in src/app/persist.rs: it reads every src/ui/*.rs at test time, bans direct app.cfg writes (assignment, compound assignment, &mut, in-place mutating methods, also across line breaks), and asserts update_cfg's body calls self.mark_cfg()
why: App::new needs an eframe CreationContext, audio, database and MPRIS, so no unit test can build an App and drive a settings widget; the scan plus the one-setter body check covers every UI write path
evidence: measured: src/app/mod.rs App::new(cc: &eframe::CreationContext, ...) starts AudioHandle, db::open, mpris::start; no test constructs App; precedent include_str! source test in src/mpris.rs serve_claims_instance_name_before_player
result: open

## 2026-12-20T11:13:37Z — Bronnikov Aleksandr

phase: -
decision: settings.rs library_roots.remove(i) also goes through update_cfg although the C3 grep does not match it
why: it is a UI config write; leaving it direct would keep a second style and the key-check scan bans in-place mutating calls on app.cfg
evidence: measured: src/ui/settings.rs 'app.cfg.library_roots.remove(i);' followed by app.mark_cfg()
result: open

## 2026-12-20T12:40:06Z — Bronnikov Aleksandr

phase: -
decision: One cover lookup thread with per-slot generations serves both covers
why: A single staleness rule; skipping tracks cannot drop an info request and vice versa; art::find keeps one call site
evidence: inferred: slice-12 plan Task 1; git grep shows art::find only in start_cover_worker
result: open

## 2026-12-20T12:45:17Z — Bronnikov Aleksandr

phase: -
decision: Committed key-check tests assert that a cover answer newer than every request is not current, beyond the plan's older-answer cases
why: Plan Task 1's is_current planted defect includes 'generation >= stored'; older-answer cases cannot distinguish that from equality, so a future-generation assertion is needed for the committed test to go red on it
evidence: measured: with is_current using >=, stale_cover_answer_is_dropped fails at 'an answer newer than every request is not current'; with == it passes
result: open

## 2026-12-20T12:49:37Z — Bronnikov Aleksandr

phase: -
decision: Convert app.cfg.library_roots.remove(i) to app.update_cfg too
why: The C3 grep does not see this in-place mutation, but it is a config write from the UI and the slice goal is every UI config write through one setter
evidence: measured: grep -nE 'app\.cfg\.[a-z_.]*\.(remove|push|insert|clear|retain|truncate|extend|sort|pop)\(' src/ui/*.rs prints nothing after the change
result: open

## 2026-12-20T12:58:53Z — Bronnikov Aleksandr

phase: -
decision: The UI config source scan matches any app followed by whitespace and .cfg, and skips balanced [...] groups in the path
why: rustfmt splits chains before .cfg and indexed writes put [i] in the path; matching the bare app is conservative (myapp.cfg would also count) and keeps the real src/ui scan at 0 hits
evidence: measured: cargo test persist::tests, 11 passed, ui_never_writes_cfg_directly green
result: open

