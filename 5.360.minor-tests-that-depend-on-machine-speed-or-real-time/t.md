# Minor: tests that depend on machine speed or real time

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Tests that depend on the speed of the machine. The first three fail when a step takes more than 1 s of real time, which a loaded machine can reach. The last three wait a fixed 0.5 s or 1 s to show that nothing happens, which makes the suite slower and proves less on a slow machine, where the unwanted scan may come later. `dead_engine_reported_once` (`src/app/events.rs:1099`) still polls with a limit of 5 s (old finding RB35).
   - Where: src/job.rs:262, src/app/mod.rs:2358, src/app/tag_edit/tests.rs:652, src/app/events.rs:3359, src/app/events.rs:3529, src/app/events.rs:3658
   - Done when: upper bounds are far above the expected time or are replaced by an order of events, and "nothing happens" is shown by a fake clock or a counter after a known event.

2. One test waits for a real job against the wall clock. `every_command_starts_unmoved` polls the job for missing files every 5 ms and fails after 5 s, so a heavily loaded machine can fail it. This belongs to the "tests under load" part of open task 319.
   - Where: src/ui/playlist_panel.rs:4775-4780
   - Done when: the test feeds the report of the job itself, or waits on the channel without a limit of its own.

3. Theme watcher tests still depend on real waiting time. Old finding RB44, now mostly fixed by a control write. The tests still wait for real quiet periods, so on a very busy machine a late event can fail `ignores_files_outside_the_theme_dir`.
   - Where: src/theme_watch.rs:112, src/theme_watch.rs:156
   - Done when: the path filter and the debounce are tested with given events and times, or the remaining risk is accepted.

4. Time limits in the Hyprland tests are tight. The tests assert that a call took less than `TIMEOUT` (500 ms) or half of a test limit. A loaded machine can break them without a defect, as open task 299 reports for other tests.
   - Where: src/video/hypr.rs:219, src/video/hypr.rs:229
   - Done when: the tests check the order of events or use a limit that a loaded machine does not reach.

5. Some tests depend on the real clock. The seek into another link must return within 500 ms, although the mender already gives a 3 s bound. `a_tag_write_does_not_stop_the_playing_or_the_next_file` plays files in real time. `Watchdog` aborts the whole test process 30 s after it starts, so one slow test on a loaded machine hides the results of all others.
   - Where: src/audio/engine/tests/stall.rs:1828, src/audio/engine.rs:6364, src/audio/engine.rs:6475-6501
   - Done when: the 500 ms bound is raised to the 2 s used by the similar tests, and the watchdog has a limit that a loaded machine does not reach.
