# Minor: engine structure, audio handles, threads, MPRIS client

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. The PulseAudio connection code lives in `sink_watch`, and part of it is repeated in `sink_pin`. The bounded connect (with its `unsafe` code), the handshake deadline, the closer and both timeouts serve two clients but sit in the module that follows the default sink. The socket and cookie lookup is written in both. This costs locality: a fix to connecting must be looked for in an unrelated module and made twice, and the pin's watchdog thread is called `sink-watch-deadline`.
   - Where: src/audio/sink_watch.rs:174, src/audio/sink_watch.rs:191, src/audio/sink_watch.rs:231, src/audio/sink_watch.rs:276-279, src/audio/sink_pin.rs:19-21, src/audio/sink_pin.rs:239-240
   - Done when: one private module of `audio` finds the server, connects and applies the deadline, and `sink_pin` imports nothing from `sink_watch`.

2. `AudioHandle` still shows its channel ends, and `Command` holds engine-internal commands. `tx`, `events` and `tap` are public and writable, and `SetOutput` and `Shutdown` can be built by any app code. Production code uses only `events` (read) and `tap`; the rest serves tests that replace `events`. This is old finding AB21, now in a milder form.
   - Where: src/audio/mod.rs:188, src/audio/mod.rs:189, src/audio/mod.rs:191
   - Done when: `tx` is private, tests give their event receiver to `for_test`, and the app cannot build `SetOutput`.

3. `Player` covers commands but not the position. The trait is described as the two players behind one interface, yet `App::position` matches on the backend itself. This costs leverage: a caller that holds a player cannot ask it where it is.
   - Where: src/app/transport.rs:741, src/app/player.rs:49
   - Done when: `position` is part of `Player` and `App::position` has no match on the backend.

4. `lent` and `engine` import each other. `lent` is the lower module, but it takes `guard` and `seek_target` from `engine`. `guard` wraps decoder calls, and in production only `lent` makes those. This costs locality: the file thread cannot be read without the 1,565 lines above it.
   - Where: src/audio/lent.rs:13, src/audio/engine.rs:1539, src/audio/engine.rs:1548
   - Done when: `guard` and `seek_target` live in `lent` or `decoder`, and `lent` imports nothing from `engine`.

5. One `Answer` type for reads, seeks and reopens leaves impossible arms in the engine. The type is shared so that the engine can wait on one receiver. The price is three `debug_assert!(false, ..)` arms, which do nothing in a release build. This costs locality: the pairing of call and answer is checked by the caller.
   - Where: src/audio/lent.rs:46, src/audio/engine.rs:648, src/audio/engine.rs:979, src/audio/engine.rs:1354
   - Done when: `Reader::read` and `Reader::seek` return their own result types, and the three arms are gone.

6. Dropping something on a thread with a bounded wait is written twice, with two policies. `drop_detached` and `video::Closer::close` do the same job. When the thread cannot be started, the first drops the value on the caller's thread, which can block the UI on a hung sound server, while the second leaks it for exactly that reason. This costs locality. Two unrelated types are also named `Closer` (`video` and `sink_watch`).
   - Where: src/audio/output.rs:247, src/audio/output.rs:259-263, src/video/close.rs:44
   - Done when: both use one helper with one rule for a failed thread start.

7. `mpris.rs` holds the second-launch client and reaches up into the app. The MPRIS player, the second-launch client, the notifications and the file URL codec share one file, and `forward_url` calls `crate::app::expand_tilde`. This costs locality. It is old finding AB28, still there.
   - Where: src/mpris.rs:310, src/mpris.rs:388
   - Done when: `grep -n "crate::app" src/mpris.rs` finds nothing.

8. A speed change takes effect without an event, so the UI waits with a timer. State, seek and track changes arrive as events, but the published speed does not. The UI compares two speeds each frame, asks for repaints and keeps `speed_wait_since`. This costs leverage: the caller must know when the engine rebases its clock. It is old finding AB20, still there.
   - Where: src/ui/main_panel.rs:200-210, src/app/playback.rs:366, src/app/playback.rs:396
   - Done when: the engine reports or repaints at the publish, and `speed_wait_since` is gone.
