## 2026-12-30T05:24:45Z — Bronnikov Aleksandr

Measure loudness in the library header and in Settings: track and album gain (-18 LUFS) in the database only, a gain from file tags always wins. Tracks within 0.006 LU of ffmpeg, albums within 0.071 LU. Commits e4cb5ad to 0058cf5.

