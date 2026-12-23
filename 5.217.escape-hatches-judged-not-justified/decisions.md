## 2026-12-23T01:22:56Z — Bronnikov Aleksandr

phase: -
decision: Decoder duration site gets a private track_duration(Option<f64>) helper with a unit test; mpv out-of-range values dropped silently; sink-watch expect left to Slice 12
why: WAV cannot reach Duration::MAX so no file-based test; silent drop matches non-finite handling; same file as Slice 12 Task 1
evidence: inferred: src/audio/decoder.rs:383-384, src/video/events.rs:111-158, slice-12.md step 5
result: open

