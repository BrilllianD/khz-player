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

