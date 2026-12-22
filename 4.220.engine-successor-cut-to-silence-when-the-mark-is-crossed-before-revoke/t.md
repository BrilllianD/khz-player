# Engine: successor cut to silence when the mark is crossed before revoke

Found in the Slice 2 re-review of epic 193 (pre-existing, not introduced by Slice 2).

When the output callback crosses the gapless mark before the engine handles `PrefetchNext(None)`, the successor is already audible; the revoke then sets `play_until` to the mark, which is below `consumed`. Playback cuts to silence and ends with `TrackEnded`, and no `Advanced` event is sent.

- Where: src/audio/engine.rs revoke path (around :890-902), src/audio/output.rs fill.
- Done when: a revoke that arrives after the mark was crossed keeps the successor playing as the current track (emits `Advanced`) or is ignored, with a test for this order.
