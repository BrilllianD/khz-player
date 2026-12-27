## 2026-12-26T02:16:52Z — Bronnikov Aleksandr

Also take the leftover from the 221 review (minor, by reading, no test): at 4 hung probes, with a stale prefetch_wait and two answers in one handle_probe_events call, one video can play once as audio. Smallest fix: before the answers loop in handle_probe_events add self.video_probe.extend(answers.iter().cloned()).

## 2026-12-27T14:44:54Z — Bronnikov Aleksandr

Plan: ~/.claude/plans/khz-0.7/slice-6b.md, 4 tasks. Waits for the user on two points before Task 1: skip a silent file after 10 s, and no display while a file opens.

## 2026-12-27T18:24:49Z — Bronnikov Aleksandr

User, 2026-12-27: a file that gives no answer for 10 s is reported and playback STOPS (no skip to the next track). The main panel must show that a file is being opened. Both differ from the plan's assumptions; the plan goes back to the designer.

## 2026-12-27T18:33:14Z — Bronnikov Aleksandr

Slice 6b started (engine side); the display follows in 6c.

## 2026-12-27T18:36:43Z — Bronnikov Aleksandr

User, 2026-12-27: during the video probe (up to 5 s) the old track keeps sounding. A video that mpv does not open in time also gets a deadline: it is reported and playback stops, as for music. The second point differs from the plan's assumption; slice 6c goes back to the designer.

## 2026-12-27T18:44:34Z — Bronnikov Aleksandr

User, 2026-12-27: limit the number of stuck mpv cores. Past the limit a new video is refused with a message until the mount answers or the player restarts; music still plays. Slice 6c goes back to the designer for this.

