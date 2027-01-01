# `sink_pin` ends silently, and the stub `VideoPlayer`

🟡 `sink_pin` depends on a private name inside cpal and ends without a word when it is not found. The pin finds our stream by `cpal-pulseaudio-{pid}`, a string from the inside of cpal 0.18.2 that is not part of its interface. If a cpal update changes it, `run` returns `Ok(())` with no log line, and a named output follows the default sink again. `Cargo.lock` pins 0.18.2 and the packages build with `--locked` or `--frozen`, so the break can only come with a deliberate `cargo update`. Then the only tests that use a real cpal stream are ignored by default, so the release gates stay green. This costs locality: a maintainer finds no trace of the cause.

🟡 The build without `video` carries a second `VideoPlayer` with 14 dead bodies. The stub implements all of `MpvPort` for a type that cannot be constructed, only because the app names `VideoPlayer` in order to box it. The module is shallow and costs locality: each new port method must also be added here. A miss does not pass silently, because the gate runs clippy with `--no-default-features`; the cost is the double edit.

- Strength: Strong (The build without `video` carries a second `VideoPlayer` with 14 dead bodies)
- Where: src/audio/sink_pin.rs:309, src/audio/sink_pin.rs:311; src/video/mod.rs:62, src/video/mod.rs:72-115, src/app/mod.rs:643
- Done when:
  - a pin that finds no stream of ours logs a warning with the name it looked for, and the cpal version is either fixed exactly or the ignored live test is a listed step of a cpal update.
  - `video` offers one function that returns a boxed `MpvPort` or an error, the build without `video` only returns the error, and the stub type is gone.
