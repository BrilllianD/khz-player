# Minor: decoder, audio sinks and the video window

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Damaged packets shorten the track. A packet that fails to decode is skipped and no silence takes its place. The engine counts pushed frames, so after damage the shown position is behind the real place in the file until the next seek.
   - Where: src/audio/decoder.rs:504-513
   - Done when: a test with one broken packet in the middle decodes to the same number of frames as the intact file, or the design says that the drift is accepted.

2. A bus error while forwarding reads as "no player runs". `name_has_owner(...).unwrap_or(false)` hides a D-Bus error. With a held instance lock the user then waits 10 s and is told that no player owns the name, although the bus failed.
   - Where: src/mpris.rs:420-424
   - Done when: an error of `name_has_owner` gives a `Forward::Failed` that names the bus error.

3. `traks_to_hide` reads without the budget that `audio_traks` has. It walks the box tree with small unbuffered reads, before the scan that `SCAN_BUDGET` limits. A file made of very many tiny boxes, above all on a network share, is read in full here. The engine gives up on the file after 10 s, but its thread goes on reading.
   - Where: src/audio/mp4.rs:123-147, called at src/audio/decoder.rs:323
   - Done when: the test `scan_of_endless_boxes_stops_at_the_budget` also runs `traks_to_hide`, with the same bound on reads.

4. mpv's own pause at the end is silent in one order only. With `keep-open=yes` mpv pauses itself at the end. When the `pause` change arrives before `eof-reached`, the mapper sends `Paused(true)` and then `Ended`. The app handles both, so only a short "Paused" can show in the window and in MPRIS. The test `pause_after_eof_is_silent` proves the other order.
   - Where: src/video/events.rs:183-190, src/video/events.rs:365
   - Done when: `plays_generated_file_to_end` asserts that no `Paused` comes before `Ended`, or the mapper test covers both orders.

5. Raising the video window has no fallback when the Hyprland signature is stale. Old finding RB74, still visible. `raise` returns as soon as the environment variable is set, and the focus thread only logs a failed connect. A player started from an old tmux session then does nothing on Alt+V, and the `ontop` fallback is never tried.
   - Where: src/video/player.rs:302-305
   - Done when: a failed focus request leads to the `ontop` toggle, shown by a test with a socket path that does not exist.

6. The set-up of a track is written twice. Old finding RB77, still visible. `from_source` picks the track, its parameters, `Timing` and the decoder by hand, and `TrackSetup::new` does the same for chain links. A change to one can miss the other.
   - Where: src/audio/decoder.rs:369-379, src/audio/decoder.rs:428, src/audio/decoder.rs:900-914
   - Done when: `from_source` builds its decoder and timing through `TrackSetup::new`.
