## 2026-12-27T18:39:15Z — Bronnikov Aleksandr

phase: -
decision: After a keyboard seek the popup shows the live playback position for one second, not a target computed in the UI
why: The engine and mpv clamp and add up repeated seeks themselves; a second calculation in the UI would show wrong times while a key is held
evidence: inferred: seek_target clamps to 0.5 s before the end and SeekRelMs counts from the last target in src/audio/engine.rs
result: open

## 2026-12-27T18:39:16Z — Bronnikov Aleksandr

phase: -
decision: The seek popup is painted inside the main panel above the bar, not as an egui tooltip or window
why: It takes no clicks, needs no pointer and stays under dialogs
evidence: inferred: egui tooltips need a hovered widget and hide right after a click
result: open

