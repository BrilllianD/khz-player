# Engine tests that always assert and do not depend on timing

`speed_is_published_only_after_the_clock_is_rebased` passes without asserting when every
attempt is late (RY28). Several engine tests depend on wall-clock windows or real-time
scheduling (RY29). The in-place tempo marks are untested for chained changes and for
in_rate != out_rate (RY30).

- Where: `src/audio/engine.rs:739-746,1373-1391,1918-1935,2193-2250,2305-2313`
- Done when: the speed test asserts `checked > 0`; the glitch check runs on deterministic
  `fill` stepping and the reopen test on a handshake; a 44.1 kHz tone at 1.5x on 48 kHz with
  two changes before the first mark lands within 1 ms.
