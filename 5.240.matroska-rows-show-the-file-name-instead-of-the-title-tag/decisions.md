## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: The title reader follows a SeekHead entry to an Info block after the clusters, but never walks past the first cluster
why: Editors that change a title in place can move Info to the end; walking clusters costs a read per cluster
evidence: inferred: symphonia-format-mkv demuxer.rs also stops at the first cluster and follows the SeekHead
result: open

## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: A title that is not valid UTF-8 or is longer than 4096 bytes counts as no title, so the file name shows
why: A row with replacement characters or a damaged length is worse than the file name
evidence: guess: no such file was found on this machine
result: open

## 2026-12-27T01:37:31Z — Bronnikov Aleksandr

phase: -
decision: Title is read by a bounded EBML walk in src/library/matroska.rs, which stats the path before opening it
why: An mpv media-title read works only during playback; opening a FIFO first would wait for a writer
evidence: inferred: symphonia 0.6.1 keeps the title private; test fifo_is_not_opened passes
result: open

