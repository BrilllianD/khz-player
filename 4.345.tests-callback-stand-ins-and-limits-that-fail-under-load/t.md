# Tests: callback stand-ins, and limits that fail under load

The second half belongs with epic 319 and task 299.

🟡 Five hand-written stand-ins for the callback, which differ in what they honour. `take_left`, `consume`, `hear` and `Rig::take` each repeat the flush ack and the pop from the ring. Only `Rig` respects `play_until` and resets it with the flush. The other three would count frames past a revoke limit as played, and a limit left behind by mistake would not stop them. The revoke test around src/audio/engine.rs:4930 uses such a stand-in; the tests next to it need the real callback to check the same border. A change of the callback protocol must be made in all five places. `fake_callback` (`src/audio/engine.rs:1574-1591`) is the fifth: it honours `paused` and ignores `play_until`. The revoke border is covered with the real callback by the next test, so no check is missing today.

🟡 Download and watcher tests depend on short time limits. The "never killed" tests use a stall limit of 300 to 500 ms with output about every 100 ms, so a pause of a few hundred milliseconds kills the fake download. `done_on_child_exit_with_descendant_holding_stderr` needs under 2 s. `real_files_are_seen_leaving` compares exact batches with a quiet time of 100 ms, and `the_owner_never_waits_for_the_thread` needs under 100 ms. CLAUDE.md requires `cargo test` before each commit, so a loaded machine blocks commits with false failures. Task 299 covers only the audio baseline tests. This belongs to epic 319.

- Where: src/audio/engine.rs:3635-3657, src/audio/engine.rs:4651-4662, src/audio/engine/tests/stall.rs:530-550, src/audio/engine/tests/baseline.rs:323-342; src/download.rs:2125, src/download.rs:2249, src/download.rs:2279, src/download.rs:2037, src/library_watch.rs:2272, src/library_watch.rs:2299
- Done when:
  - one test helper does the flush ack, the limit and the commit, and the callers only choose what they collect.
  - these tests use an injected clock, or limits at least ten times larger than the step, and pass repeatedly under a full CPU load.
