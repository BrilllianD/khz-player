# Docs: `docs/design.md`, README and man page behind the code

🟡 `docs/design.md` claims to be in sync and is not. the module layout lacks `app/opening.rs`, `library/matroska.rs`, `ui/key_menu.rs`, `ui/row_motion.rs` and `video/close.rs`. The widget list names `SelectableLabel`, while `clippy.toml` forbids the `selectable_label` call in favour of `widgets::steady_selectable`. The shortcut heading names `wants_keyboard_input`, while the gate is `keys_allowed`, with its own rule for Tab focus. The Omarchy plugin is not described at all. The cost is locality: this is the map that maintainers and agents are told to trust, and it drifted in the same way before. Sections it calls in sync describe older code: the position is given without the speed factor (`:153`), the engine loop as a 2 to 5 ms poll although it blocks when idle (`:107`), the spectrum tap after the volume with its bands divided by it although it sits before it and nothing is divided (`:63`, `:179`), and `stream.start()` is `stream.play()` (`:163`). The schema part and the plugin are behind too.

🔵 README names settings by labels that do not exist. the README sends the reader to "Play video in a separate window" and "Notify on track change", but the labels are "Video window" (`settings.rs:500`) and "Notifications" (`settings.rs:525`). The Appearance list also omits "Playlist text" and "Playlist row effects".

🔵 The man page does not mention the log file. FILES has no entry for `~/.local/state/khz-player/khz-player.log`, and ENVIRONMENT omits `XDG_STATE_HOME`, which moves it. The README has both. The README's `Tab` focus keys and the library tree keys are also missing from KEYS.

🔵 The man page is behind the code. `XDG_STATE_HOME`, the log file `~/.local/state/khz-player/khz-player.log` and the proxy variables are missing, although README has all of them. The date is 2026-12-23, older than the last content change.

🔵 The design text on high EQ bands is wrong (old RB82, still shows). The design says the band frequency is clamped to 0.45 of the output rate. The code bypasses such a band, which is the better behaviour.

- Where: docs/design.md:5, docs/design.md:20, docs/design.md:208, docs/design.md:224; README.md:387, README.md:448; khz-player.1:205, khz-player.1:216; khz-player.1:1, khz-player.1:205, khz-player.1:216; docs/design.md:168, src/audio/dsp.rs:35-38
- Done when:
  - every file under `src/` outside the tests has a line in the module layout, checked by a test or a gate script, and the two statements match the code.
  - every quoted setting name in the README is a label in `settings.rs`.
  - `man khz-player` names the log file and the variable that moves it.
  - ENVIRONMENT and FILES name them and the date is current.
  - the design line says "bypassed".
