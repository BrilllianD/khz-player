## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Take the length of a fragmented track from tfdt plus the last run, not from the sum of sample durations
why: ffmpeg writes zero durations into one-sample fragments, so the sum gives a wrong bitrate
evidence: measured: frag_every_frame file sums to 8.8 s of 20 s and would show 436 kbps instead of about 192
result: open

