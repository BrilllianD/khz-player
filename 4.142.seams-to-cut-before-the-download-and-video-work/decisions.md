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

