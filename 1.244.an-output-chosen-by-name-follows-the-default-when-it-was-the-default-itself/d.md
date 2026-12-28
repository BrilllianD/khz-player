## 2026-12-28T11:33:27Z — claude

slice 16 task 1 starts at aca2bea

## 2026-12-28T11:51:52Z — claude

a3db758 pushed, gate exit 0. Private PipeWire session: with the pin 5/5 idle and 10/10 loaded, without it 0/3 and 0/3. Closed after the slice 16 review. Video sound is not pinned (README).

## 2026-12-28T12:47:05Z — claude

A named output stays on its device when the system default changes. a3db758, 0724631, f4487e6. Live in a private PipeWire session at 0724631: 5/5 idle, 9/10 loaded, the failure was a mixer move that did not hold, now its own task. f4487e6 (slow answer to a move) is covered by a fake-server test only. Video sound is not pinned (README).

