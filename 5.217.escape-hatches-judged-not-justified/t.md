# Escape hatches judged not justified

`Duration::from_secs_f64` on unbounded finite values panics above `Duration::MAX`
(`src/audio/decoder.rs:355`, `src/video/events.rs:112,120`); `.expect("spawn sink-watch")` panics
the app where the other helper threads log (`src/audio/sink_watch.rs:112`); `#EXTINF:nan`
becomes 0 s (`src/m3u.rs:43`); test-only `stretch.rs` methods use `allow(dead_code)` instead of
`#[cfg(test)]` (`src/audio/stretch.rs:91,157`).

- Where: the lines above
- Done when: `try_from_secs_f64` is used at the three sites, sink-watch logs a failed spawn, NaN
  in `#EXTINF` gives no duration, and the two methods are `#[cfg(test)]`.
