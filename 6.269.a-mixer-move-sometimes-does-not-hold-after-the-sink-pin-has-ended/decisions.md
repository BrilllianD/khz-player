## 2026-12-29T15:20:49Z — claude

phase: -
decision: The deciding check moves the stream twice per arm: with pactl and over a connection that stays open
why: It separates a server that loses moves under load from a move lost because pactl leaves at once
evidence: measured: private-session trial with pacat, moves lost: pactl 11 of 120, short proxy 8 of 120, connection kept 0.5 s 0 of 120; with and without a target alike (10 and 9 of 120 one-shot)
result: open

