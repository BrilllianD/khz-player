## 2026-12-26T02:15:07Z — Bronnikov Aleksandr

phase: -
decision: Panel X restarts a playing track by writing MPRIS Position 0; a playing track that cannot seek is left playing
why: Quickshell drops play() while Playing, and Stop then Play in one handler loses the Play; Position 0 reaches the same engine seek as the window's X without a change in src/mpris.rs
evidence: inferred: read quickshell 2b4501a player.cpp setPlaybackState and setPosition, src/app/events.rs:734, src/audio/engine.rs:386-408
result: open

