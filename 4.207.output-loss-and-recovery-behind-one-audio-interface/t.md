# Output loss and recovery behind one audio interface

`device_lost` is written by the callback, the stall watch, `start` and `reopen`; `init_error`
repeats the fact; the retry interval, Spectrum rebuild, prefetch re-announce, mpv `set_device`
and sink-follow trigger live in app/events.rs reading public handle fields (AY4). The stream
error closure has no seam or test (RY24). Pulse `server_info` has no timeout, so a stalled
server hangs sink-watch and the back-off never runs (RY21); dropping the pulse client strands
its reactor thread and socket on every reconnect (RY22).

- Strength: Worth exploring (AY4)
- Where: `src/audio/output.rs:358-383`, `src/audio/mod.rs:153-157,187,270`,
  `src/audio/sink_watch.rs:140,184`, `src/app/events.rs:185-258`
- Done when: the app sees loss and recovery through one audio-owned call and `grep -n
  "device_lost\|init_error\|opened_sink" src/app` returns only it; the error mapping is a
  function with a test of its four cases; a never-answering info call returns within 2 s; the
  thread count stays flat over 5 back-off cycles against a fake socket.
