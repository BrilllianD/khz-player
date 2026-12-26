## 2026-12-26T03:54:49Z — Bronnikov Aleksandr

phase: -
decision: Length comes from the container via symphonia, and mpv's length fills only rows without one, in memory; no library DB write
why: A DB write during playback can block the UI thread while a scan holds the lock; Re-read all tags repairs old rows
evidence: inferred: playlists store only paths and rows are read again through tags::read
result: open

## 2026-12-26T03:54:50Z — Bronnikov Aleksandr

phase: -
decision: The Matroska title is left for a separate task
why: symphonia keeps the segment title private, so it needs an own EBML parser or a new mpv property path
evidence: inferred: symphonia-format-mkv 0.6.1 segment.rs parses the title but the demuxer does not expose it
result: open

