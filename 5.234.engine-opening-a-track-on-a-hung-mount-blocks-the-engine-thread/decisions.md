## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Commands that arrive while a file opens act on that pick: Play, Pause and Seek are kept in the opening record, Stop drops it, speed/output/prefetch/revoke run as with no track
why: Same result as today, when they queued behind the blocking open, so nothing new for the app to handle
evidence: inferred: Engine::handle runs commands in order after load at c4cb566
result: open

## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: A file with no answer for 10 s ends in LoadFailed, so the app shows a message, mutes the row and skips on; a late answer is dropped
why: Reuses the one failure path of the app; 10 s leaves room for a disk that spins up or a slow share
evidence: guess: 10 s was not measured; the app path is on_load_failed in src/app/events.rs
result: open

## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Stuck open threads are bounded to 8 plus one per further folder, picks and prefetches together; over that a pick waits and is reported at the deadline
why: A flat limit would refuse healthy files after a dead share was skipped through; a mount lookup gets symlinked music folders wrong
evidence: inferred: skip_failed walks the whole list, one open per track, after each failure
result: open

## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Loads get their own result channel and ids; the prefetch path and its generation stay
why: Gapless joins must not change, and a load result can never be taken for a successor
evidence: inferred: one shared generation would let a late load result land in next
result: open

## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Reads of an already open file and the reopen in seek_heard stay on the engine thread
why: Moving decoding off the engine thread is a much larger change than opening files
evidence: inferred: fill calls next_frames, seek_heard calls reopen on the engine thread
result: open

## 2026-12-27T18:32:30Z — Bronnikov Aleksandr

phase: -
decision: A file with no answer for 10 s is reported and playback stops: LoadFailed with play false; the row is muted and picking it again retries. Replaces the earlier decision to skip on
why: The user chose to stop on 2026-12-27; play false already means report and stay, so no new event is needed
evidence: inferred: on_load_failed in src/app/events.rs calls skip_failed only when play is set
result: open

## 2026-12-27T18:32:30Z — Bronnikov Aleksandr

phase: -
decision: The limit of 8 stuck open threads plus one per further folder stays, although nothing skips through a dead share any more
why: A flat limit would still block healthy files in other folders after a few picks on a dead share
evidence: inferred: each pick can add an open of its own and one of its successor
result: open

## 2026-12-27T18:32:30Z — Bronnikov Aleksandr

phase: -
decision: The display of an opening file is its own slice 6c, kept in the app: shown after 300 ms as 'Opening: 5. Artist - Title', one wait from the pick through the video probe and the open
why: Only the app sees the probe wait; the delay keeps fast local opens from flickering
evidence: guess: 300 ms was not measured
result: open

## 2026-12-27T18:32:30Z — Bronnikov Aleksandr

phase: -
decision: Stop while a file opens keeps its name in the panel, and Play opens that file again
why: Otherwise Play would load the previous track or the row under the cursor
evidence: inferred: App::play and Engine last_path, read at 62aef17
result: open

## 2026-12-27T18:32:30Z — Bronnikov Aleksandr

phase: -
decision: A video that ends while a newer pick waits for its probe does not advance the list
why: The advance would replace the track the user just picked
evidence: inferred: VideoEvent::Ended calls on_track_end without looking at deferred
result: open

## 2026-12-27T18:40:58Z — Bronnikov Aleksandr

phase: -
decision: A video that mpv has not opened (no file-loaded) 10 s after the load is reported and playback stops: no skip, row muted, a new pick retries; paused loads count too
why: The user chose a limit as for music on 2026-12-27; the app probe comes before it, so about 15 s in all
evidence: guess: 10 s was not measured for mpv
result: open

## 2026-12-27T18:40:58Z — Bronnikov Aleksandr

phase: -
decision: No separate limit for links in mpv
why: No link reaches mpv, links are only downloaded
evidence: inferred: ytdl is no in src/video/player.rs; m3u, MPRIS and the adder drop anything that is not a local file
result: open

## 2026-12-27T18:40:58Z — Bronnikov Aleksandr

phase: -
decision: At the deadline the app drops the whole mpv core with its event channel, so a late file-loaded starts nothing, and the next video gets a new core
why: A core with a stuck open never gets to the next file
evidence: measured: libmpv 0.42 with an open callback that never returns; stop and loadfile answer at once, the queued file does not start, a second core plays
result: open

## 2026-12-27T18:40:58Z — Bronnikov Aleksandr

phase: -
decision: VideoPlayer is closed on its own thread; the UI waits at most 500 ms
why: mpv_destroy does not return while an open is stuck, so today picking music or quitting would freeze the window
evidence: measured: mpv_destroy blocked for more than 6 s in the same experiment; the freeze of the window itself is inferred from Drop in src/video/player.rs
result: open

## 2026-12-27T18:40:58Z — Bronnikov Aleksandr

phase: -
decision: A video picked behind a stuck one moves to a new mpv after 1 s, not at once
why: A new core at every pick would flash the window when skipping fast through healthy videos
evidence: guess: 1 s was not measured
result: open

## 2026-12-27T18:49:04Z — Bronnikov Aleksandr

phase: -
decision: At most 4 stuck mpv cores; past that a new video is refused. Replaces the assumption that stuck cores are not limited.
why: The user asked for a limit. 4 equals MAX_HUNG, the unanswered probes the app already accepts; one dead mount still leaves room for healthy videos, and the cost stays small.
evidence: measured: with null outputs each stuck core costs about 3 MB and 11 threads (libmpv 0.42)
result: open

## 2026-12-27T18:49:04Z — Bronnikov Aleksandr

phase: -
decision: Stuck means: a close that has not returned within its 500 ms wait. Every close is counted while it runs, and the count is only read when a new core would be created.
why: The UI thread waits during those 500 ms, so a normal close is never seen as stuck, and a core that finishes later stops counting by itself.
evidence: inferred: only the UI thread closes cores and reads the count
result: open

## 2026-12-27T18:49:05Z — Bronnikov Aleksandr

phase: -
decision: A refused video stops playback with a message: no skip, no sound-only fallback, video is not turned off for the session. Turning video on past the limit shows the message and the sound goes on.
why: Same as for a silent file, as the user chose. Turning video on picks nothing new, so there is nothing to stop.
evidence: guess: the case of turning video on was not asked
result: open

## 2026-12-27T18:49:05Z — Bronnikov Aleksandr

phase: -
decision: Quitting with stuck cores waits at most 500 ms for the current core and leaves the others to the end of the process.
why: They cannot be freed, and settings are saved before any core is closed.
evidence: measured: a process with 5 stuck cores exits at once (null outputs)
result: open

## 2026-12-27T18:49:05Z — Bronnikov Aleksandr

phase: -
decision: The deadline and the limit for videos move from slice 6c to a new slice 6d. Replaces task 3 of slice 6c.
why: With the limit slice 6c would weigh more than 8; 6c ships alone without it.
evidence: inferred: 6c weighs 6 and 6d weighs 8 by the plan's sizing rules
result: open

