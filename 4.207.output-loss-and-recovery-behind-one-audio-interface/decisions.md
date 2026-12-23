## 2026-12-23T01:01:49Z — Bronnikov Aleksandr

phase: -
decision: Bound pulse server_info with async_io::Timer (direct dep async-io 2, already in tree via zbus) and close the reactor by shutting a socket clone on drop
why: futures-lite has no timer; a per-query helper thread costs one thread per second; shutdown(Both) on a try_clone makes the crate's reactor read EOF and exit without patching the crate
evidence: measured: cargo tree -i async-io shows v2.6.0 via zbus; pulseaudio-0.3.2 reactor.rs:346 returns Disconnected on Ok(0)
result: open

