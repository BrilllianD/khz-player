## 2026-12-29T14:54:46Z — claude

Fix designed: ~/.claude/plans/khz-0.7.3/slice-3.md, accepted. Defaults: playback stops after 10 s even if the next track is healthy (only when seeking back into a dead file in the last 0.3 s before a join); the wait itself is not shown. Goes to a branch first and is merged only if dropouts under load do not rise.

## 2026-12-29T16:01:05Z — claude

Dead mount during a track reproduced (yman 262, part 1). Commit 56e2d42 (tests only). Headless run with a release build of 56e2d42's product code (same as c17cca5), private sound session, hangr.c with a close() wrapper.

With the cut (session.sh pick 1):

```
Server String: /tmp/tmp.4vyuELiAyP/run/pulse/native
18:58:41.130 playing: Playing a.flac 2.816015
18:58:41.242 cut=1: Playing a.flac 3.328027
18:58:53.343 12 s later: Playing a.flac 5.269342
engine in hrtimer_nanosleep
18:58:58.574 5 s after next: Playing c.flac 0.000010
18:59:01.628 3 s after mend: Playing c.flac 2.538674
recorded 18.4 s; 2 gaps, 15405.5 ms; (at s, ms): [(2.01, 15402.7), (17.43, 2.8)]
```

Without the cut (pick 0):

```
Server String: /tmp/tmp.4vyuELiAyP/run/pulse/native
18:59:09.497 playing: Playing a.flac 2.986672
18:59:09.529 cut=0: Playing a.flac 2.986674
18:59:21.558 12 s later: Playing a.flac 15.125340
engine in __futex_wait
18:59:26.711 5 s after next: Playing c.flac 4.778672
18:59:29.744 3 s after mend: Playing c.flac 7.808005
recorded 18.4 s; 1 gaps, 2.6 ms; (at s, ms): [(12.26, 2.6)]
```

With the cut: one silence of 15.4 s from 2.0 s into the recording until the mend, the engine thread waits inside the shim's read (hrtimer_nanosleep), and MPRIS names c.flac at 0.00 s 5 s after Next. The 2.8 ms gap at 17.4 s is the track change, also present without the cut (2.6 ms).

Failing tests, committed ignored (cargo test --lib tests::stall:: -- --ignored), in audio::engine::tests::stall:
- a_pick_loads_while_a_read_hangs
- a_pick_loads_while_a_seek_hangs
- a_pick_loads_while_the_reopen_hangs
- run_takes_a_pick_while_a_pipe_read_hangs

Not covered: chained Ogg seeks into another link use File::open past any source; a kernel that hangs in lseek or close is only imitated.

## 2026-12-29T18:25:32Z — Bronnikov Aleksandr

Output of healthy files pinned (yman 262, part 2). Commit 42cac6b (tests only): 17 tests in audio::engine::tests::baseline, green 3 times in a row, expected values computed inside the test (bit comparison of every sample, frame count, event log).

Dropouts of the base under CPU load, release build of 42cac6b, private sound session (session.sh of the plan's appendix, `load N`), headless, no build or test running beside it.

Command, per run: `D=$D BIN=$D/khz-player taskset -c 4,5 dbus-run-session -- bash $D/session.sh load N [stop]`
CPUs 4 and 5 (two physical cores; the whole session, loops and recorder bound to them; checked: Cpus_allowed_list 4-5, no realtime scheduling). N is the number of busy `sh` loops. SECS=60. Machine: 32 threads, other work of the user running.

Calibration `load 0 stop` (player stopped for 1 s): 64.2 s recorded, 1 gap, 1045.8 ms (repeated at the end: 1 gap, 1046.2 ms). Machine load average before/after: 10.12 53.82 107.20 / 7.00 42.44 98.79.

| run | loops | recorded s | gaps | total ms | load average before | after |
|---|---|---|---|---|---|---|
| probe | 2 | 58.7 | 0 | 0.0 | 5.52 34.09 91.49 | 10.67 29.63 85.77 |
| probe | 4 | 58.0 | 0 | 0.0 | 10.67 29.63 85.77 | 10.77 25.90 80.40 |
| probe | 8 | 58.7 | 0 | 0.0 | 10.77 25.90 80.40 | 10.45 22.37 74.93 |
| 1 | 8 | 58.7 | 0 | 0.0 | 10.45 22.37 74.93 | 10.36 19.58 69.87 |
| 2 | 8 | 58.0 | 0 | 0.0 | 10.36 19.58 69.87 | 11.55 18.07 65.69 |
| 3 | 8 | 58.7 | 0 | 0.0 | 11.55 18.07 65.69 | 10.88 16.30 61.37 |
| 4 | 8 | 58.7 | 0 | 0.0 | 10.88 16.30 61.37 | 10.75 14.95 57.39 |
| 5 | 8 | 58.7 | 0 | 0.0 | 10.75 14.95 57.39 | 10.65 14.00 53.97 |

No load gave gaps, so the highest (8) was used. Five runs, gaps: lowest 0, median 0, highest 0; total ms: 0.0, 0.0, 0.0.

Limit of this base: it is zero, so it shows that 8 loops on 2 CPUs do not starve the unchanged player, not how close it is to starving. Slice 3 uses the same binding and alternates a build of 42cac6b with its own binary.

## 2026-12-29T18:35:07Z — Bronnikov Aleksandr

The dropout counts posted for the base have a limit: the script reports 0 gaps for a recording without sound and does not count silence at its ends. The calibration run did hear the player, the load runs were not checked for it. Slice 3 measures the base again with that check, and only those runs are compared.

## 2026-12-29T20:26:01Z — Bronnikov Aleksandr

 # yman 262, slice 3, task 3: healthy files are untouched (measured 2026-12-29)

 ## Commits
- Base of the dropout runs: 967372f (parent of task 1).
- New: branch 262-lent, 3099f3a (on top of bbf55fd task 1 and 3f2781d task 2). Not merged, not pushed.

 ## Result
No rise in dropouts: 0 gaps and 0.0 ms in all five base and all five new runs. Every baseline case gives the same samples and log with delayed reads and seeks. One behaviour difference outside the baseline cases is listed under "Finding".

 ## Dropout runs
Release builds (`cargo build --release --locked`) of 967372f (`base`) and 3099f3a (`new`), built before the runs; no build or test of this task ran beside them. Other work of the user ran on the machine (rustc, chromium, other sessions): load averages below.

Script: appendix of slice-2.md, plus: prints the audible range, refuses (exit 1) a silent recording or one whose audible part is more than 2 s shorter than the recording, `sleep ${WAIT:-12}`, `REC=` picks the recorded sink, `hangr.c` with `close` added.

    D=$D BIN=$D/{base,new} SECS=60 taskset -c 4,5 dbus-run-session -- bash $D/session.sh load 8

$D/state, data and cache were emptied before each run. Order: base1, new1, ... base5, new5.

| run | gaps | total ms | recorded s | audible s | load before -> after |
|---|---|---|---|---|---|
| base1 | 0 | 0.0 | 58.0 | 0.02-58.03 | 28.81 23.06 15.85 -> 34.97 26.93 17.77 |
| new1 | 0 | 0.0 | 58.7 | 0.02-58.71 | 34.97 26.93 17.77 -> 20.39 24.20 17.53 |
| base2 | 0 | 0.0 | 58.7 | 0.02-58.71 | 20.39 24.20 17.53 -> 20.59 23.37 17.72 |
| new2 | 0 | 0.0 | 58.0 | 0.02-58.03 | 20.59 23.37 17.72 -> 17.34 21.90 17.66 |
| base3 | 0 | 0.0 | 58.7 | 0.02-58.71 | 17.34 21.90 17.66 -> 14.23 20.08 17.33 |
| new3 | 0 | 0.0 | 58.7 | 0.02-58.71 | 14.23 20.08 17.33 -> 21.16 20.59 17.71 |
| base4 | 0 | 0.0 | 58.7 | 0.02-58.71 | 21.16 20.59 17.71 -> 22.37 21.17 18.14 |
| new4 | 0 | 0.0 | 58.7 | 0.02-58.71 | 22.37 21.17 18.14 -> 19.09 20.52 18.15 |
| base5 | 0 | 0.0 | 58.7 | 0.02-58.71 | 19.09 20.52 18.15 -> 17.49 19.51 17.96 |
| new5 | 0 | 0.0 | 58.7 | 0.02-58.71 | 17.49 19.51 17.96 -> 23.23 20.87 18.54 |

Highest of base: 0 gaps, 0.0 ms. Median of new: 0 gaps, 0.0 ms. No run was refused or repeated.

Controls (`load 0 stop`, one SIGSTOP of 1 s):
- base: 1 gap, 1046.0 ms at 5.08 s; load 17.26 20.42 13.85 -> 19.47 19.93 14.15.
- new: 2 gaps, 1067.2 ms: 1045.8 ms at 5.06 s and 21.4 ms at 35.65 s; load 19.47 19.93 14.15 -> 33.08 23.39 15.79. The second gap is not explained and was not repeated; it was the run with the highest load (1-minute 33). It is not part of the rise rule, which covers the loaded runs.
- silent sink (`REC=B ... load 0`, SECS=5): `REFUSED: silent or cut-short recording`, rc=1.

 ## Headless pick runs (new binary, taskset -c 4,5)

    D=$D BIN=$D/new WAIT=<5|16> taskset -c 4,5 dbus-run-session -- bash $D/session.sh pick <1|0>

- WAIT=5 pick 1 (load 16.95 19.61 18.24): `next` at 22:58:37.507 during the cut, `1 s after next: Playing c.flac 0.640004`; one gap of 3094.0 ms at 2.13 s (the hang, until the pick).
- WAIT=5 pick 0 (load 13.62 18.65 17.95): one gap of 2.4 ms at 5.27 s, none above 50 ms.
- WAIT=16 pick 1 (load 16.19 18.94 18.06): `16 s later: Stopped a.flac` before `next`; run.log: `cannot play .../a.flac: no answer, its disk or network mount may be down`; then c.flac plays.

 ## Tests
- `cargo test --lib tests::baseline::` and `tests::stall::`, three times: 18 passed and 42 passed, 0 failed.
- Gate: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --locked --no-default-features -- -D warnings` clean; `cargo test` 1441 passed, 0 failed, 7 ignored, plus 10 passed.

 ## Red tests (planted one at a time in a copy, `cargo test --lib audio::engine::`; 155 passed without a defect)
| defect | red |
|---|---|
| `decoded` drops the frames of a late answer | 16 baseline tests, the late-read revoke, 3 stall tests |
| held commands run in reverse order | held_commands_run_in_order (new) only |
| a held seek is not replaced by a newer one | the_newest_seek_target_wins, seeks_while_the_reopen_is_out_follow_it, relative_seeks_and_play_count_from_the_heard_position |
| one answer channel for all readers (superseded read used) | a_pick_while_a_read_hangs_sounds_only_the_pick |
| thread mark drops before the decoder | a_dropped_reader_whose_thread_is_stuck_is_listed_until_it_ends and both the_engine_goes_on_when_..._cannot_be_closed |
| no `waiting()` gate on TrackEnded | a_seek_after_the_last_read_does_not_end_the_track |
| no re-anchor while a restart is late | a_late_restart_announces_the_successor_at_once, a_late_seek_after_a_restart_shows_the_target, a_resume_with_a_late_seek_shows_the_position |
| `fill` checks `waiting()` before `push_buf` | a_seek_plays_the_ring_until_the_answer, the_join_waits_for_the_reopen, a_late_reopen_that_cannot_open_seeks_the_successor |
| mark announced while the reopen is out | the_join_waits_for_the_reopen |
| stuck threads not counted for a folder | stuck_threads_count_toward_the_opens_of_their_folder |
| no drain in `revoke_successor` | a_revoke_while_the_first_read_of_the_successor_is_out, revoke_keeps_the_stretched_tail, revoke_drains_the_carried_resampler_up_to_the_mark |

 ## Finding for the merge decision
A revoke that arrives while the first read of the successor is late, in a carried Tempo chain at (44100, 44100), ends the predecessor's tail differently from a plain join. Against the in-time join: Tempo 0.75 differs in 10113 samples, max 0.405, over the last ~5080 frames (~106 ms); Tempo 1.5 in 8321 samples, max 0.402, over ~4220 frames (~88 ms). Same length. Varispeed and the cross-rate Tempo cases differ in 0 samples. Cause: the held revoke runs in `answered` right after the one packet of the successor, before `fill` goes on, so `revoke_successor` drains the stretcher (the existing drain branch). On 967372f the slow read blocked the engine and the ring was refilled before the revoke, so the tail would match the join (inferred from the code, not measured on base). The new test pins the current behaviour with its own reference.

 ## The unexplained gap of the control run, repeated (main agent, 2026-12-29)

`load 0 stop`, five runs per binary in turns, fresh release builds of 967372f and 3099f3a, `taskset -c 4,5`, the same script with the check for silent and cut-short recordings. Every run has exactly the one gap of the planned 1 s stop; the second gap of 21.4 ms (1024 frames, one output buffer) did not come back.

```
base1 load 14.65>7.26: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1024.5 ms; (at s, ms): [(5.08, 1024.5)]
new1 load 7.26>11.13: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1046.0 ms; (at s, ms): [(5.06, 1046.0)]
base2 load 11.13>10.80: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1024.5 ms; (at s, ms): [(5.08, 1024.5)]
new2 load 10.80>12.54: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1045.8 ms; (at s, ms): [(5.08, 1045.8)]
base3 load 12.54>13.20: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1045.8 ms; (at s, ms): [(5.06, 1045.8)]
new3 load 13.20>5.93: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1046.3 ms; (at s, ms): [(5.06, 1046.3)]
base4 load 5.93>3.49: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1045.8 ms; (at s, ms): [(5.08, 1045.8)]
new4 load 3.49>3.50: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1024.5 ms; (at s, ms): [(5.08, 1024.5)]
base5 load 3.50>8.09: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1045.8 ms; (at s, ms): [(5.08, 1045.8)]
new5 load 8.09>8.84: audible 0.02-64.17 s; recorded 64.2 s; 1 gaps, 1045.8 ms; (at s, ms): [(5.08, 1045.8)]
```

Decision on the finding: accepted. A revoke that meets a late first read of the successor ends the predecessor with its own drained tail, by the drain that existed before; same length, no baseline value changed.

## 2026-12-29T20:26:01Z — Bronnikov Aleksandr

Fixed in bbf55fd, 3f2781d, 3099f3a, a6ea66d, merged to main. A file that stops answering no longer blocks the engine: Stop, Pause and another pick act at once, and after 10 s without an answer the player stops and says so. Limits: while paused, or while no audio output opens, the report about a gapless successor waits. A real network mount was not tried.

