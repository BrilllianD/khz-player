# App tests: behaviour instead of source grep

`speed_reaches_mpris_and_mpv`, `update_cfg_marks_dirty` and `ui_never_writes_cfg_directly`
`include_str!` the sources and match substrings, and R5 found the same in the audio tests
(RY6). Stateful App paths have no tests (RY7). The speed slider's drag-versus-click apply rule
is inline in the egui closure with no test (RY8). The presets save test checks a temp name that
is never created (RY11).

- Where: `src/app/events.rs:1321-1376`, `src/app/persist.rs:226-349,398-405`,
  `src/app/playback.rs:182-213`, `src/app/playlists.rs:257-294`, `src/app/transport.rs:357-371`,
  `src/ui/settings.rs:376-386`, `src/eq_presets.rs:213`
- Done when: an `App` harness with fake audio, video and MPRIS senders asserts the messages and
  the grep tests are gone; the slider rule is a pure function with a test; the presets test
  lists the directory.
