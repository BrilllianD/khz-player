## 2026-12-20T11:05:45Z — Bronnikov Aleksandr

phase: -
decision: Shared private: AudioHandle gains narrow setters/getters (set_volume, set_balance, set_sleep_gain, set_eq, set_replay_gain(mode,preamp,untagged), out_rate, device_lost); RG_* codes re-exported as crate::audio::RG_*, rg_mode_code stays in src/app/playback.rs
why: Smallest change that hides Shared; keeps the config-to-code mapping and its test where they are
evidence: inferred: 13 sites outside src/audio in eq.rs, events.rs, playback.rs, app/mod.rs
result: open

