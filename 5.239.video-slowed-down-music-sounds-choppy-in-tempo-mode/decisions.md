## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Use mpv's rubberband filter with its default options (engine finer) in Tempo at a speed other than 1.0
why: closest to an ideal slowed signal; larger scaletempo2 windows make drums worse
evidence: measured: band level error at 0.70x on a chord and drum mix: rubberband 2.91 dB, our engine 4.12, scaletempo2 default 3.68, best other scaletempo2 3.95; CPU about 6% of one core
result: open

