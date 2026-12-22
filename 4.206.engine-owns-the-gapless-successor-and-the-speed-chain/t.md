# Engine owns the gapless successor and the speed chain

`respeed` and `switch_output` drop the prefetched successor and rely on three app call sites to
call `refresh_prefetch` in the right order (AY2). The varispeed/tempo chain is tested by
`tempo.is_some()` at many sites in `fill`, `switch_to_next`, `respeed_in_place` and
`check_progress`, and the ReplayGain placement depends on it (AY3).

- Strength: Strong (AY2), Worth exploring (AY3)
- Where: `src/audio/engine.rs:106-171,680,722,773-801,963-1080,1167`,
  `src/app/playback.rs:331,353`, `src/app/events.rs:212`
- Done when: `PrefetchNext(Some(b))` then `SetSpeed(1.5)` still gives `Advanced(b)` with no second
  `PrefetchNext`, and the three app calls are gone; one `Chain` type answers `process`, `finish`,
  `held` and `change_speed` with tests for both adapters, and `fill` has no tempo branch.
