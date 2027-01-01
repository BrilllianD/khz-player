# Minor: tests that check nothing, restate code or copy helpers

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. The wait loop of the tests is written again in many modules. "Poll, sleep 1 ms, fail after N s" is written by hand each time, with limits that differ (5 s, 10 s). When a limit proves too short on a loaded machine, each copy has to be found.
   - Where: src/app/events.rs:2417, src/app/events.rs:2614, src/app/events.rs:3194, src/app/stats.rs:1645, src/app/playlists.rs:1470, src/app/downloads.rs:1269, src/app/tag_edit/tests.rs:66, src/job.rs:179
   - Done when: one test helper takes the condition, the step and the message, and these places use it.

2. Two tests pass without checking anything when their set-up fails. Without `mkfifo`, or as root, the test returns early and counts as passed, and nothing in the output shows it.
   - Where: src/app/transport.rs:2127, src/app/persist.rs:2233
   - Done when: the skip is printed, or the missing tool fails the test.

3. A rule of the code is checked by a hand-written source scanner. `ui_never_writes_cfg_directly` searches the text of `src/ui` with about 120 lines of scanner, which knows only the variable name `app` and only the top level of the folder (`src/ui/tag_dialog/` is not read). A write through another name passes. It is of the kind named in the old finding RY6.
   - Where: src/app/persist.rs:504, src/app/persist.rs:350
   - Done when: the compiler enforces the rule (a private field with a read-only getter) and the scanner is gone.

4. Tests that restate the code are still there. `default_matches_app_new` lists the default values again and would not find a fault (old finding RB36). `debounce_waits_and_caps` still tests the debounce with a visibility (`pub(super)`) that a test does not need (old finding RB37).
   - Where: src/app/ui_state.rs:222, src/app/persist.rs:534
   - Done when: the first is removed or checks behaviour, and the second is private.

5. Test helpers for painted text and clicks are written again in each module. These collect painted texts on their own although `painted_texts` (src/ui/mod.rs:448) is shared. The copies do not check the clip rectangle, so a test can find a text that is scrolled out of view. The press-and-release event pair is also rebuilt by hand in most modules.
   - Where: src/ui/info_dialog.rs:775, src/ui/jobs_dialog.rs:549, src/ui/prompt_dialog.rs:114, src/ui/tag_dialog/tests.rs:120
   - Done when: the dialog tests read painted texts through one helper that respects clipping.

6. The v6 column setup is still copied across the database tests. the `ALTER TABLE tracks ADD COLUMN rg_*` statements are written out three times (RB71 of the previous review, still there).
   - Where: src/library/db.rs:851, src/library/db.rs:881, src/library/db.rs:1173
   - Done when: one test helper holds the statements.

7. The tag-safety tests pass without running when ffmpeg is missing. this is RB78 of the previous review, still there and now wider. The error, full-disk and kill tests all `return` green when `ffmpeg` is not installed, and `cargo test` hides the skip line of a passing test. The repository has no CI, and the gate in `CLAUDE.md` does not name ffmpeg as required.
   - Where: src/library/tag_write/tests.rs:324, src/library/tag_write/tests.rs:421, src/library/tag_write/tests.rs:471, src/library/tag_write/format_tests.rs:902, src/audio/decoder.rs:1160
   - Done when: the documented gate fails, or visibly reports skipped tests, on a machine without `ffmpeg`.

8. Without ffmpeg many decoder and video tests pass and check nothing. Old finding RB78, still visible. `ffmpeg_fixture` prints "skip" and returns `None`, and the tests return early and count as passed. On a machine without ffmpeg the gate is green with most of the seek coverage missing.
   - Where: src/audio/decoder.rs:1159-1162
   - Done when: the full gate fails, or reports the number of skipped tests, when ffmpeg is missing.

9. The named pipe test does not open the pipe. Old finding RB79, still visible. `open_does_not_scan_a_named_pipe` checks `is_regular_file` only, so it would pass if `Decoder::open` stopped using that guard.
   - Where: src/audio/decoder.rs:1438-1458
   - Done when: the test calls `Decoder::open` on the pipe and fails when the guard is removed.

10. Seeks in Matroska are tested with Opus only. `open_mkv_at` has its own lead and time arithmetic, with another path for codecs that are not Opus (`coarse` is `None`). No test seeks in an mkv or webm with Vorbis, AAC or FLAC.
   - Where: src/audio/decoder.rs:2400-2483
   - Done when: `check_noise` also runs for a webm with Vorbis and an mkv with AAC.

11. EQ steps are described as click-free but no test checks it (old RB85, still shows). The gains move 15 % of the remaining distance every 64 frames, so a large change is a series of small steps and not a continuous ramp. The comment says that toggling never clicks. The tests check only the final gains and that the output is finite, and none runs at 96 kHz.
   - Where: src/audio/dsp.rs:153, src/audio/dsp.rs:162-191
   - Done when: a test toggles the EQ with one band and the preamp at 12 dB on a running sine, at 48 and 96 kHz, and bounds the sample-to-sample jump.

12. Tests pass without checking when a tool is missing. Without `mkfifo` or ffmpeg these tests return early and count as passed. The AAC gapless border, the seek after the end of an m4a file, chained Ogg and the hung pipe are then untested, and nobody sees it.
   - Where: src/audio/engine.rs:2089, src/audio/engine.rs:2605, src/audio/engine.rs:7198, src/audio/engine.rs:7270, src/audio/engine/tests/stall.rs:455, src/audio/engine/tests/stall.rs:1800
   - Done when: the early return prints what was skipped, or a variable set for the release gate turns it into a failure.

13. Small test leftovers. The first line of the comment on `consume` is lost, so it starts in the middle of a sentence. Two tests still build their directory from the process id instead of `config::test_dir` (old RB86, still shows).
   - Where: src/audio/engine.rs:4650, src/audio/engine.rs:1670, src/audio/engine.rs:1801
   - Done when: the comment is whole and both tests use `config::test_dir`.

14. The benches leave out the stretcher. EQ, spectrum, resampler and decoder have a bench. The Tempo chain, which does the most work per frame, has only an ignored test with a wall-clock limit, so a slowdown there is not seen.
   - Where: benches/perf.rs:218, src/audio/stretch.rs:394-409
   - Done when: `perf.rs` has a bench of the stretcher or the Tempo chain at 1.5x.
