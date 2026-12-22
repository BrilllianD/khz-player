## 2026-12-22T20:26:14Z — Bronnikov Aleksandr

phase: -
decision: Sleep gain lives in a new App field sleep_gain written only by App::set_sleep_gain; VideoPlayer::set_volume takes (volume, sleep_gain) so every mpv volume path must pass the gain
why: AudioHandle.shared is private and src/audio is owned by running slices; a required parameter makes a forgotten gain a compile error
evidence: inferred: src/audio/mod.rs:151 shared private; mpv volume set only at src/app/playback.rs:301 and src/app/transport.rs:241
result: open

## 2026-12-22T20:26:14Z — Bronnikov Aleksandr

phase: -
decision: Extract App::apply_video_events(evs) from handle_video_events so the video error arm is testable on the Slice 4 harness (video None)
why: harness has no fake video until Slice 18; source-grep tests are being replaced by Slice 9
evidence: measured: src/app/events.rs:106-110 polls self.video then matches inline
result: open

