## 2026-12-29T13:33:25Z — claude

Moved to 0.9.0: the ReplayGain scan (258) needs it first. Schema v9.

## 2026-12-30T05:24:45Z — Bronnikov Aleksandr

The loudness job decodes whole library files with progress and Cancel; results are stored by path and file stamp (schema 9), a changed file is measured again. Recorded sound had no gap while measuring. Commits 8336a68, aa094df, 7707615.

