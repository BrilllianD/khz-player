## 2026-12-22T20:19:24Z — Bronnikov Aleksandr

phase: -
decision: RY19: mp4.rs reads every soun trak into AudioTrak{id (tkhd), edit, sample_bytes}; Decoder matches it to symphonia's track id; elst honoured only when exactly one non-empty entry with media_rate 1 remains (empty edits ignored), otherwise no trim
why: symphonia 0.6.1 keys tracks by tkhd id and ignores elst; multi-segment edits cannot be expressed as one trim window and must keep today's behaviour
evidence: measured: symphonia-format-isomp4-0.6.1 demuxer.rs:53 Track::new(trak.tkhd.id); recheck-g2 RY19 elst one entry media_time 1024
result: open

