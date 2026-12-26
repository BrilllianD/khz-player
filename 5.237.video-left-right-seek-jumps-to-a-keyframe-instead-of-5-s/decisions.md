## 2026-12-26T03:54:49Z — Bronnikov Aleksandr

phase: -
decision: Relative video seeks use relative+exact, also for held keys
why: Keyframe seeks miss the asked time; mpv merges queued relative seeks, so there is no backlog
evidence: measured: keyframes 0/8/16 s, +5 -2 gives 5 and 3 instead of 8 and 0; 40 held seeks on 1080p with 20 s GOP settle 0.25 s after the last
result: open

