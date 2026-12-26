# Video: slowed-down music sounds choppy in Tempo mode

Found in the 0.6.1 hand-check walkthrough (yman 222, item B3), build 82c53bc, mpv 0.42.0.

Steps: set the speed mode to Tempo, speed 0.70x, play a music video.
Expected: as clean as an audio track at the same speed.
Actual: the user hears slightly choppy sound. The same excerpt as an audio track (our engine, Tempo, 0.70x) is clean, and so is the video at 1x.

By ear, video at 0.70x: Tempo choppy in both runs. Varispeed was reported choppy in the first run and clean in the second, including after switching from Tempo while playing.

Measured on the recorded mpv output stream:
- no silent gaps during steady Tempo playback, no PipeWire errors in `pw-top`;
- a 440 Hz tone in Tempo has no discontinuities and keeps its pitch;
- Varispeed at 0.70x matches an ffmpeg reference (block correlation 0.9998, constant lag).

So no audio is lost. Likely cause (inferred, not proven): `set_speed` in `src/video/player.rs:198` only sets `audio-pitch-correction`, which leaves the stretching to the default mpv filter (scaletempo2), while audio tracks go through our own stretcher. Worth trying: the mpv `rubberband` filter where libmpv has it, or other scaletempo2 window settings.

- Done when: a music video at 0.70x in Tempo mode sounds as clean to the user as the same audio track.
