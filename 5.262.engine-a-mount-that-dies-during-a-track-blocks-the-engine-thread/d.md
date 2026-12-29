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

