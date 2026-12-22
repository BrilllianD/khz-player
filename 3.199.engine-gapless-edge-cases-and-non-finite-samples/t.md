# Engine: gapless edge cases and non-finite samples

`PrefetchNext(None)` in the gapless window leaves up to 0.3 s of the successor in the ring and
`TrackEnded` stops without a flush, so the next track blips (RY25). A failed seek after
`restore_predecessor` returns before any flush, so A replays from 0 behind B's audio (RY26).
NaN or Inf decoded samples enter the stretcher, resampler and device unchecked; `soft_clip(NaN)`
is NaN, so with EQ off NaN reaches the device (RY27).

- Where: `src/audio/engine.rs:620-656,872-880,1019-1032,1165-1176`, `src/audio/output.rs:522-523`
- Done when: after `TrackEnded` from a revoked successor `consume` returns no frame of B; an
  unseekable A seeked inside the gapless window gives `Advanced(B)` and never A's frame 0; a
  float WAV with one NaN frame gives finite output from 50 ms after it, in Tempo and Varispeed.
