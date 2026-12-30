# 0.10.0: DJ-style playback control panel (speed, pitch and more)

Add a separate panel for controlling playback like a DJ console.

Decided by the user on 2026-12-27: all four groups are wanted.
- 0.8.0, this task: pitch independent of speed, fine speed slider, temporary nudge, cue points, A-B loop.
- 0.8.1, its own epic: filter, band kill, echo, BPM and beat loops.

Starts with a design session with the user (sketch, keys, ranges, behaviour on track change), then a loop spike.
Plan: /home/bronnikov/.claude/plans/snuggly-seeking-nest-of-a3391b33-e4f9-4ae6-b49e-5147243d9895.md (slices D1 to D7).
- Done when: the panel controls all of the 0.8.0 list, and pitch 0 sounds bit-identical to the version before.

User wrote:
> мне так понравилось изменять скорость вопсроизведения с тоном, что теперь я думаю что нужна еще одна панель, которая позволяет управлять воспроизведением типа диджейского пульта, изменение скорости, тона и многих других фишек которые управляют воспроизведением

Origin: written by the user; checked against the code at c4cb566 on 2026-12-27.
