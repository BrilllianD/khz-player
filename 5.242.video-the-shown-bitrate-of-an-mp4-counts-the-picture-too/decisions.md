## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: The row takes the bitrate of the first audio trak from the audio module's own scan (stsz bytes over stts length); the decoder uses the same function and the same length
why: One calculation for both, without a full symphonia open per scanned file
evidence: measured: 65 reads and 488 KB for a 47-minute AAC mp4, 15 reads for an mp4 without audio
result: open

