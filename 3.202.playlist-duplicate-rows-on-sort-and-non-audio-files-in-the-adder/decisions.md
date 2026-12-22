## 2026-12-22T20:31:12Z — Bronnikov Aleksandr

phase: -
decision: Adder media check is a private is_media(p) = tags::is_audio(p) || tags::has_video(p) in src/library/adder.rs, applied to the single-file branch and to existing M3U entries; has_video probes only when is_audio is false; folder walk and missing M3U entries unchanged; M3U rejects get their own 'skipped N entries that are not audio or video' Problem
why: D18 default; keeps blocking probe off the common audio path and keeps the existing folders-or-playlists message and its test intact
evidence: inferred: src/library/adder.rs:108-142, src/library/tags.rs:26,299, recheck-g4.md RY17
result: open

## 2026-12-22T20:31:12Z — Bronnikov Aleksandr

phase: -
decision: Sort and randomize permute a Vec<usize> of row indices and remap current, cursor and queue through one private permute helper shared with move_selected; resume_at stays cleared and selection cleared as today
why: RY16 fix sketch; move_selected already maps by index, one helper avoids a second remap copy
evidence: inferred: src/playlist.rs:305-361
result: open

