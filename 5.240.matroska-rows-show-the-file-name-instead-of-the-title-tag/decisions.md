## 2026-12-27T01:20:30Z — Bronnikov Aleksandr

phase: -
decision: The title reader follows a SeekHead entry to an Info block after the clusters, but never walks past the first cluster
why: Editors that change a title in place can move Info to the end; walking clusters costs a read per cluster
evidence: inferred: symphonia-format-mkv demuxer.rs also stops at the first cluster and follows the SeekHead
result: open

