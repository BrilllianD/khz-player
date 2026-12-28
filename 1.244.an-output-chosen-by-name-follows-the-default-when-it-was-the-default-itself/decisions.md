## 2026-12-28T10:54:59Z — Bronnikov Aleksandr

phase: -
decision: Pin the stream from a sink-pin thread: subscribe to pulse events and move our stream back to its named sink once the default differs
why: cpal 0.18.2 and pulseaudio 0.3.2 cannot set node.link-group or node.dont-move without a fork; reopening gives a gap each time; polling leaves up to 1 s on the wrong device
evidence: measured: private PipeWire 1.6.12 / WirePlumber 0.5.19 with a cpal stream, 0 of 41 default changes left the named sink under full CPU load; a mixer move and an unplug behave as today
result: open

