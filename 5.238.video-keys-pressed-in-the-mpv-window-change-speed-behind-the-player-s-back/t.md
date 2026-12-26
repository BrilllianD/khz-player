# Video: keys pressed in the mpv window change speed behind the player's back

Found in the 0.6.1 hand-check walkthrough (yman 222, item B3), build 82c53bc, mpv 0.42.0.

Steps: play a video at 1x, focus the video window, press `]` once.
Expected: the same as in the player window, a step of 0.05, with the speed mark and MPRIS `Rate` following.
Actual: mpv applies its own default binding (`] multiply speed 1.1`). The video runs at 1.1x while the player and MPRIS still say 1x.

Measured from the MPRIS position: 1.004 before the key, 1.109 after it, `Rate` 1 both times. With the speed set through the player the measured values are right: 1.0, 1.05, 0.7 and 1.5 gave 1.001, 1.049, 0.699 and 1.492.

Cause (read in the code, not fixed): `src/video/player.rs:52` sets `input-default-bindings=yes`, and the observed properties are only `pause`, `time-pos`, `duration` and `eof-reached`, so a speed change made by mpv never reaches the player.

Not tested, but the same defaults bind `{` `}` Backspace (speed), `9` `0` `/` `*` and the wheel (volume) and `m` (mute); none of these properties is observed either.

- Done when: speed and volume keys in the video window either act through the player or do nothing, and the shown speed is always the real one.
