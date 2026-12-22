## 2026-12-22T20:19:24Z — Bronnikov Aleksandr

phase: -
decision: RY19: mp4.rs reads every soun trak into AudioTrak{id (tkhd), edit, sample_bytes}; Decoder matches it to symphonia's track id; elst honoured only when exactly one non-empty entry with media_rate 1 remains (empty edits ignored), otherwise no trim
why: symphonia 0.6.1 keys tracks by tkhd id and ignores elst; multi-segment edits cannot be expressed as one trim window and must keep today's behaviour
evidence: measured: symphonia-format-isomp4-0.6.1 demuxer.rs:53 Track::new(trak.tkhd.id); recheck-g2 RY19 elst one entry media_time 1024
result: open

## 2026-12-22T20:19:24Z — Bronnikov Aleksandr

phase: -
decision: Edit window applied in Decoder::next_frames in track ticks (start..start+len), seek target offset by start, reached and duration reported in content time; fragmented mp4 (mvex) gets no trim and file-size kbps
why: one window reuses the skip_until tick arithmetic; fragmented files have no stsz and were out of the finding
evidence: inferred: decoder.rs:440-450 skip_until path, mp4.rs:89 mvex early-out
result: open

## 2026-12-22T20:19:24Z — Bronnikov Aleksandr

phase: -
decision: Key check (AAC gapless pair) is one new test appended to src/audio/engine.rs mod tests, written after Slice 2 commits land; Tasks 1-3 stay in decoder.rs and mp4.rs
why: engine test helpers (test_engine, prefetch_now, take_left) are private to engine.rs mod tests; Slice 2 edits engine.rs concurrently
evidence: measured: engine.rs:1507,1540,2320 helpers inside mod tests at :1197
result: open

## 2026-12-22T22:18:26Z — Bronnikov Aleksandr

phase: -
decision: The mp4 bitrate divides by the track's full duration as Symphonia reports it (the stts total), not by a separately parsed mdhd duration
why: It is the length of the samples that stsz sums, equals mdhd in well-formed files, and needs no second parser
evidence: inferred: symphonia-format-isomp4 0.6.1 demuxer.rs:308-315 builds Track.duration from stts.total_duration for non-fragmented files
result: open

