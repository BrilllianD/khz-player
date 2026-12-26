# Video: Left/Right seek jumps to a keyframe instead of 5 s

Found in the 0.6.1 hand-check walkthrough (yman 222, item B2), build 82c53bc, mpv 0.42.0.

Steps: play a video, press Right or Left (or `playerctl position 5+`).
Expected: the position moves by 5 s, as the README and the man page say and as audio tracks do.
Actual: it lands on the next or previous keyframe. The test clip has a keyframe every 8.33 s (the x264 default at 30 fps), so each press moves about 8.3 s.

Measured over MPRIS while paused:
- video: 30.633, then +5 s: 41.667, +5 s: 50.000, -5 s: 41.667, -5 s: 33.333 (all of them keyframe times);
- audio: 10.000, then +5 s: 14.999.

Absolute seeks (click on the seek bar) are exact.

Cause (read in the code, not fixed): `seek_rel` in `src/video/player.rs:185` sends mpv `seek <s> relative` without the `exact` flag, and mpv seeks to keyframes for relative seeks by default.

- Done when: a relative seek on video moves by 5 s regardless of the keyframe spacing.
