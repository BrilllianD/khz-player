## 2026-12-22T20:31:12Z — Bronnikov Aleksandr

phase: -
decision: Adder media check is a private is_media(p) = tags::is_audio(p) || tags::has_video(p) in src/library/adder.rs, applied to the single-file branch and to existing M3U entries; has_video probes only when is_audio is false; folder walk and missing M3U entries unchanged; M3U rejects get their own 'skipped N entries that are not audio or video' Problem
why: D18 default; keeps blocking probe off the common audio path and keeps the existing folders-or-playlists message and its test intact
evidence: inferred: src/library/adder.rs:108-142, src/library/tags.rs:26,299, recheck-g4.md RY17
result: open

