# Playback speed control: varispeed and tempo stretch

User request 2026-12-03. Playback speed control with two modes and a switch in settings.

- Range 0.5x-2.0x, step 0.05, reset to 1.0x. Keyboard shortcut and a settings-window control; persisted in config.toml, clamped on load, covered by config tests.
- Mode switch: varispeed (pitch follows speed; resample ratio through src/audio/resample.rs and rubato, no new dependency) and tempo (pitch preserved; needs a time-stretch library - pick in design, license compatible with GPL-3.0-or-later, must build in the Ubuntu 22.04 tarball image).
- Must respect: gapless window, 20 ms seek/track fade, position and duration shown in track time, MPRIS Rate/MinimumRate/MaximumRate, spectrum, EQ order, ReplayGain.
- Video window (mpv): mirror through the mpv speed property or leave out of scope - decide in design.
- Do after 127 (end-of-track fixes touch the same engine code).
- Background: ~/mem/projects/khz-player/notes/feature-research-2026-11.md row 24 (varispeed only).
