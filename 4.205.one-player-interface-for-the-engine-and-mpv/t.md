# One player interface for the engine and mpv

The engine and mpv are two adapters of one playback concept with no shared interface: every
`t_*` in transport.rs branches on the backend, the Winamp Play rules are written twice, and the
failure paths have drifted (AY1). Volume, balance, speed, speed mode, ReplayGain, sleep gain and
EQ reach `self.audio`/`self.video` directly from playback.rs and eq.rs through public fields, so
per-backend parity is decided at each call site, which is how gaps like 184 arise (AY7).

- Strength: Strong (AY1), Worth exploring (AY7)
- Where: `src/app/transport.rs:22-33,316-386`, `src/app/mod.rs:105,107`,
  `src/app/playback.rs:300-372`, `src/app/eq.rs:6`, `src/ui/main_panel.rs:152`, `docs/design.md:33`
- Done when: one player interface with engine and mpv adapters takes load, resume, play, pause,
  stop, seek and set_speed; a test drives one transport sequence through both (fake mpv) with
  the same state and events; `audio` and `video` are private to `app`.
