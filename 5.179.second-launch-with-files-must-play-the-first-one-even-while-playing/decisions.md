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

## 2026-12-17T01:39:33Z — Bronnikov Aleksandr

phase: -
decision: Plain OpenUri keeps play_add_pending guard
why: rapid OpenUri calls from other clients while stopped must not each restart playback; costs nothing
evidence: inferred: src/app/events.rs:617-622
result: open

## 2026-12-17T01:42:06Z — Bronnikov Aleksandr

phase: -
decision: Forward falls back at once to per-file OpenUri + MPRIS Raise when BUS_NAME is owned but org.khz_player.Instance is not, or when Open returns ServiceUnknown; serve claims the Instance name before building the MPRIS Player
why: a running 0.3.x instance must still receive files without a 10 s wait; claiming Instance first makes 'BUS_NAME without Instance' mean legacy
evidence: inferred: coordinator amendment 2026-12-17; forward_to_running src/mpris.rs:251-323, serve src/mpris.rs:379-402
result: open

## 2026-12-17T02:05:02Z — Bronnikov Aleksandr

phase: -
decision: zbus interface macro takes 'crate = "mpris_server::zbus"' (not crate_path) and needs 'use mpris_server::zbus;' in scope
why: macro emits one unprefixed zbus::message::Flags path; alias avoids a direct zbus dependency
evidence: measured: cargo build errors for crate_path and without the use
result: open

