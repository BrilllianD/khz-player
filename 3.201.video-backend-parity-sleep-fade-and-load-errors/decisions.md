## 2026-12-22T20:26:14Z — Bronnikov Aleksandr

phase: -
decision: Sleep gain lives in a new App field sleep_gain written only by App::set_sleep_gain; VideoPlayer::set_volume takes (volume, sleep_gain) so every mpv volume path must pass the gain
why: AudioHandle.shared is private and src/audio is owned by running slices; a required parameter makes a forgotten gain a compile error
evidence: inferred: src/audio/mod.rs:151 shared private; mpv volume set only at src/app/playback.rs:301 and src/app/transport.rs:241
result: open

