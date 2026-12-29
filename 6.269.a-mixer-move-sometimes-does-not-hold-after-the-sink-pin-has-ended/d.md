## 2026-12-29T15:21:46Z — claude

Plan: ~/.claude/plans/khz-0.7.3/slice-6.md. Trial in a private session with pacat: a move by a one-shot pactl was lost 6 of 60 times without a pinned target and 5 of 60 with one; over a connection kept open 0.5 s, 0 of 60 and 0 of 60. So the pin is probably not at fault; the check with cpal under a set load decides after the tag v0.7.2. Default taken: kHz does not repeat a lost move, the README will say so.

