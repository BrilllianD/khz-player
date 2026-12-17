## 2026-12-17T01:39:33Z — Bronnikov Aleksandr

phase: -
decision: Second-launch forward uses a private D-Bus interface org.khz_player.Instance1 (method Open(as)) on its own zbus connection owning org.khz_player.Instance, not on the MPRIS connection
why: mpris-server 0.10 high-level Player keeps its LocalServer private; feature unstable exposes connection() only on Server/LocalServer, so sharing the MPRIS connection would mean rewriting serve() onto the trait API
evidence: measured: mpris-server-0.10.0 src/player.rs:25 server field private, no unstable accessor; src/server.rs:412 and src/local_server.rs:603 are the only cfg(unstable) connection() getters
result: open

## 2026-12-17T01:39:33Z — Bronnikov Aleksandr

phase: -
decision: Forward waits for and calls only org.khz_player.Instance; the Open handler sends Forward then Raise, so one call replaces the per-file OpenUri loop and the MPRIS Raise call
why: one name to wait on, one round trip, no ordering between two connections
evidence: inferred: forward_to_running src/mpris.rs:251-323
result: open

