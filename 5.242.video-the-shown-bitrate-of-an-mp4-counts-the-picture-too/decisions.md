## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: The row takes the bitrate of the first audio trak from the audio module's own scan (stsz bytes over stts length); the decoder uses the same function and the same length
why: One calculation for both, without a full symphonia open per scanned file
evidence: measured: 65 reads and 488 KB for a 47-minute AAC mp4, 15 reads for an mp4 without audio
result: open

## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: The mp4 scan has a total read budget of 64 MiB, each read charged at least 4 KiB; over it the file counts as not readable
why: tags::read runs it for every library file, and boxes of 8 bytes would otherwise be walked to the end of the file
evidence: inferred: 64 MiB is about 16 million samples or 16384 box headers
result: open

## 2026-12-27T01:34:05Z — Bronnikov Aleksandr

phase: -
decision: stsz and stts tables are summed by one helper, table_sum, which holds the bounds check for both
why: The read loop is the same for both tables, so one check covers both
evidence: measured: with the check removed media_length_is_the_stts_sum fails; with an unchecked u32 multiplication damaged_mp4_never_panics fails
result: open

