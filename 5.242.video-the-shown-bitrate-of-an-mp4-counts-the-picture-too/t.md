# Video: the shown bitrate of an mp4 counts the picture too

Found in hand-check walkthrough 222 (item F2).

Steps: play an `.mp4` with H.264 at 737 kbps and AAC at 18 kbps, with the video window on.
Expected: 18 kbps, the audio only, as when the video window is off in the config (`[video] enabled = false`).
Actual: 754 kbps. v0.6.1 does the same, so this is not a regression.

Cause (read in the code): `src/ui/main_panel.rs:175` falls back to the bitrate from the tags when the player gives none, and for a video the decoder that counts only audio samples (`bitrate_source` in `src/audio/decoder.rs`) is not used. The tag reader (`src/library/tags.rs:219`) returns 754 for this file.

- Done when: the same file shows the same audio bitrate with the video window on and off.
