## 2026-12-23T01:01:49Z — Bronnikov Aleksandr

phase: -
decision: Bound pulse server_info with async_io::Timer (direct dep async-io 2, already in tree via zbus) and close the reactor by shutting a socket clone on drop
why: futures-lite has no timer; a per-query helper thread costs one thread per second; shutdown(Both) on a try_clone makes the crate's reactor read EOF and exit without patching the crate
evidence: measured: cargo tree -i async-io shows v2.6.0 via zbus; pulseaudio-0.3.2 reactor.rs:346 returns Disconnected on Ok(0)
result: open

## 2026-12-23T01:01:49Z — Bronnikov Aleksandr

phase: -
decision: AudioHandle stores the wanted device and owns retry interval, failing streak and the sink-follow gate; tick() returns one queued OutputNotice {Unavailable, Fallback, Lost, Opened{rate,fallback,restored}} per call; manual switch and sink follow reopen synchronously and queue their notice
why: C5 fixes tick(&mut self) with no arguments and the grep forbids opened_sink/device_lost in src/app, so the handle must hold the device and build the Follow gate itself
evidence: inferred: outline-constraints C5 and src/app/events.rs:246-262
result: open

## 2026-12-23T01:01:49Z — Bronnikov Aleksandr

phase: -
decision: Test seam: boxed opener closure on AudioHandle plus Output with Option<cpal::Stream> and output::test_parts
why: cpal::Stream cannot be built without a device; a fake Output is the smallest way to test reopen at handle and App level
evidence: inferred: src/audio/output.rs:32-36
result: open

