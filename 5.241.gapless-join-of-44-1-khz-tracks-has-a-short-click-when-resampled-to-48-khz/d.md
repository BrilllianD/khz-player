## 2026-12-27T01:49:23Z — Bronnikov Aleksandr

on it

## 2026-12-27T02:08:11Z — claude

Released in 0.6.2 (8e9d253, tests 0c0ad99 and 60a4178). Null sink recording of the split 440 Hz FLAC pair, 44.1 to 48 kHz: residual at the join 0.46 of the amplitude in the old build, none above the threshold now, at 1.0x and 1.25x; same length as the unsplit file. The AAC pair keeps 0.12 at the join, which is in the encoded files themselves (0.12 with ffmpeg decoding too). Stop-after-current around the join and Tempo joins are unchanged. A file opened only after the previous one ended still joins as before.

