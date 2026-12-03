## 2026-12-03T16:44:57Z — Bronnikov Aleksandr

Won't fix (user decision 2026-12-03). libmpv2 7.0.1's safe API gives Event::StartFile no payload and Event::EndFile(reason) drops playlist_entry_id, so a StartFile cannot be tied to its load without raw libmpv2-sys FFI. The limit, the residual mislabel and the revisit conditions are documented on start_path in src/video/player.rs (5b893dd).

