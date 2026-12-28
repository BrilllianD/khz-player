## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Take the length of a fragmented track from tfdt plus the last run, not from the sum of sample durations
why: ffmpeg writes zero durations into one-sample fragments, so the sum gives a wrong bitrate
evidence: measured: frag_every_frame file sums to 8.8 s of 20 s and would show 436 kbps instead of about 192
result: open

## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Scan at most 2048 moof boxes, then fall back as today
why: each fragment costs about one disk seek while a track opens; 2048 covers 68 minutes at 2 s and 2.8 hours at 5 s per fragment
evidence: inferred: three reads per fragment measured on ffmpeg files, seek time assumed about 10 ms on a hard disk
result: open

