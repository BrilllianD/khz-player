# Minor: app failures, start and close

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Files that fail later are not skipped because an earlier failure count is kept. `load_failures` is reset only when a track starts or the count reaches the length of the list. After a run of failures that stopped at the end of the list, a new pick by the user continues the old count, so in a short list the player may stop at the first bad file and not go on to a good one.
   - Where: src/app/events.rs:306
   - Done when: a test with rows good, bad, bad fails the last two with repeat off, then picks row 2 again after adding a good row at the end, and the good row is reached.

2. A play that could not be written is lost at the next start. The play is counted in memory first; when the database write fails (locked for more than 5 s, full disk) only a log line is written and there is no second try. The write locks of the player itself are short, so this is rare.
   - Where: src/app/stats.rs:240
   - Done when: a failed `count_play` is tried again with the next count or at exit.

3. A database error when the equaliser preset of a track is read is swallowed. `.ok()` turns an error into "no preset saved for this track", with no log line, so the saved preset silently does not apply. Other reads of this database log their errors.
   - Where: src/app/eq.rs:107
   - Done when: the error is logged.

4. Music plays on while the closing player waits. `t_stop` is the last call of `on_exit`, after the waits for the download and for the tag run (up to 5 s). When one of them is active, the sound goes on after the user has closed the window.
   - Where: src/app/mod.rs:1453
   - Done when: the players are stopped right after `save_now`, which needs the position, and before the waits.

5. A job that panics is noticed only at the next input. A panic in the body drops the sender without a repaint request, and an idle window asks for no frames (`src/app/mod.rs:1188`). The "stopped unexpectedly" toast and the end of the progress line wait until the user moves the mouse or presses a key.
   - Where: src/job.rs:62
   - Done when: a test with a body that panics sees a repaint requested.

6. The log is trimmed only at start. The limit of 1 MiB is checked once per start. A player that runs for weeks with a message that repeats has no limit.
   - Where: src/main.rs:151
   - Done when: the log is also trimmed during a run, or the design text says that the limit holds at start only.

7. A scan can start while downloaded files are being written to the library. The guard checks the running scan and the tag runs, but not `self.dl.upserting()`, while `docs/design.md` says "Scans, upserts and tag runs never overlap". No wrong result was found: the files are on disk before the scan reads the folder, and an outdated reload is dropped by its generation. The text and the code disagree, and a later change may rely on the text.
   - Where: src/app/playlists.rs:842
   - Done when: the guard includes the upsert, or the sentence names the exception.

8. Tags of a file outside the library are read on the UI thread at track start. When the playing path is not the current row (for example its row was removed while it opened), `track_for` reads the tags from the file in the frame. On a slow network mount the window freezes for that time.
   - Where: src/app/events.rs:416, src/app/transport.rs:579
   - Done when: the tags come from the event or from a job.

9. The unused re-export of `Modals` waits for a task that is closed. The `#[expect(unused_imports)]` and its comment say that yman 208 will use the name. Task 208 is done and nothing uses it through `app`.
   - Where: src/app/mod.rs:51
   - Done when: the re-export, the attribute and the comment are gone and the build has no warning.
