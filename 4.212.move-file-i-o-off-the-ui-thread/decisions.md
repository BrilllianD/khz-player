## 2026-12-23T00:28:59Z — Bronnikov Aleksandr

phase: -
decision: Cache miss defers t_load/t_resume/reenable_video until the off-thread has_video probe answers (one pending slot, token begun at deferral, cleared by a newer load or t_stop); refresh_prefetch on a miss announces no successor and re-runs when the probe lands
why: C6 forbids has_video on the UI thread; routing a miss to the engine or by extension would send video files to the engine, the slice's Must-not-break
evidence: inferred: transport.rs route/t_load and playback.rs refresh_prefetch at 6c421ef
result: open

## 2026-12-23T00:28:59Z — Bronnikov Aleksandr

phase: -
decision: Slice 13 key check proves video routing through refresh_prefetch and plays_as_video, not through t_load to mpv
why: VideoPlayer::new opens a real mpv window (force-window=yes, video feature default); the fake player arrives in Slice 18
evidence: measured: src/video/player.rs:45-70, Cargo.toml default features
result: open

