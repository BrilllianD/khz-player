## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Pin the stream from a sink-pin thread: subscribe to pulse events and move our stream back to its named sink once the default differs
why: cpal 0.18.2 and pulseaudio 0.3.2 cannot set node.link-group or node.dont-move without a fork; reopening gives a gap each time; polling leaves up to 1 s on the wrong device
evidence: measured: private PipeWire 1.6.12 / WirePlumber 0.5.19 with a cpal stream, 0 of 41 default changes left the named sink under full CPU load; a mixer move and an unplug behave as today
result: open

## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Repeat the move until the stream is seen on its sink after 500 ms of quiet, not one move per default change
why: pipewire-pulse announces the new default before it applies it, so a single move is taken as a move to the default and pins nothing
evidence: measured: a one-shot move failed in 12 or more runs under full CPU load and in 2 of 10 idle runs
result: open

## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Video sound (mpv's own stream) keeps following the default; the README names the WirePlumber setting
why: it is another client's stream and needs its own pin; the task's accepted alternative covers it
evidence: measured: mpv with pulse/A and pipewire/A both moved to B; with linking.follow-default-target false pipewire/A stayed
result: open

## 2026-12-28T10:55:10Z — Bronnikov Aleksandr

phase: -
decision: Correction to the evidence of the repeated move: at least 11 one-shot failures were seen under full CPU load, not 12
why: the log was cut at 70 lines and shows 11
evidence: measured: 11 failed runs listed among the first 27
result: open

