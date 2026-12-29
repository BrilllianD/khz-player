## 2026-12-29T15:21:46Z — claude

Plan: ~/.claude/plans/khz-0.7.3/slice-6.md. Trial in a private session with pacat: a move by a one-shot pactl was lost 6 of 60 times without a pinned target and 5 of 60 with one; over a connection kept open 0.5 s, 0 of 60 and 0 of 60. So the pin is probably not at fault; the check with cpal under a set load decides after the tag v0.7.2. Default taken: kHz does not repeat a lost move, the README will say so.

## 2026-12-29T21:49:48Z — Bronnikov Aleksandr

Commit 0843875. Private PipeWire session, four at once, each on two physical cores with four busy loops; another project was building and testing during the series.

| Series 1, 60 runs per case | lost | late | invalid |
|---|---|---|---|
| `pactl`, no target (P1) | 15 | 0 | 0 |
| `pactl`, target A (P2) | 14 | 0 | 0 |
| kept connection, no target | 0 | 0 | 0 |
| kept connection, target A | 0 | 0 | 0 |

K = 0 of 120 runs over the two kept cases (the plan's table says "of 60" for K; it is 60 per kept case).

Control, `Mover` closed right after the move (planted, not committed): kept no target 35 of 60, kept target A 38 of 60, `pactl` 7 and 3 of 60.

Command:

    for k in 0 1 2 3; do KHZ_ROUNDS=15 D=$D bash $D/session.sh $k 4 \
      "$T" mixer_moves_under_load --ignored --nocapture >$D/series1-$k.txt 2>&1 & done; wait

`uptime` of the series:

    series 1     before: 00:29:01 up 28 min, load average: 14.23, 16.52, 13.90
                 after:  00:33:54 up 33 min, load average: 37.84, 31.31, 20.67
    drop         before: 00:34:52 up 34 min, load average: 22.78, 28.34, 20.32
                 after:  00:40:14 up 39 min, load average: 21.30, 25.02, 21.09
    one look     before: 00:42:53 up 42 min, load average: 13.79, 20.58, 20.03
                 after:  00:45:44 up 45 min, load average: 19.43, 20.88, 20.27
    series 0     before: 00:21:22 up 20 min, load average: 21.37, 17.00, 11.31
                 after:  00:26:04 up 25 min, load average: 17.50, 20.82, 14.59

Each series started with no `cargo`, `rustc` or `cargo-nextest` running (waited up to 150 s); builds started in the middle of every one (`slice-6-series*-load.txt`, one `build seen` line per 10 s sample).

 ## Spread of the losses over the rounds

Series 1, lost of 4 sessions, per round 0 to 14:

| round | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| P1 | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 2 | 2 | 2 | 3 | 0 | 1 | 2 | 1 |
| P2 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 4 | 2 | 0 | 1 | 3 | 1 |

Rounds 0 to 6 hold 3 of the 29 losses, rounds 7 to 14 hold 26. Series 0 was the other way round (rounds 2 to 8 held almost all of its 17). So losses come in stretches, likely following the other load (inferred), and the first round of a fresh session is not special: the pattern of Task 1 did not repeat.


Result 1 of the plan: the pin is cleared. The connection that leaves at once loses the move. An earlier series is not counted: its reader of `target.object` was faulty under load; its counts give the same result. The cause inside pipewire-pulse is inferred, not measured; one machine, null sinks only.

## 2026-12-29T22:09:25Z — Bronnikov Aleksandr

Closed with result 1: kHz is not at fault. Commits fb026b8, 0843875, 6b3a958, 85360ef. A move made by a connection that leaves at once, as `pactl` does, can be lost on a busy computer; the README says to repeat it. With a connection that stays open the live test lost 0 of 60 moves under load. The live test still fails under load at a later step, `system default, open` (25 of 60, older than this work): task 294. Details: /mem/projects/khz-player/notes/one-shot-pulse-moves.md. Reviewer and second review: approved, no open findings.

