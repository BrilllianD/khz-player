# Gapless join of 44.1 kHz tracks has a short click when resampled to 48 kHz

Found in hand-check walkthrough 222 (item D1), by recording the output on a virtual sink.

Steps: play two FLAC files cut from one continuous 440 Hz sine at 44.1 kHz (`media.sh`, `gapless/flac-1.flac` and `flac-2.flac`), varispeed at 1.0x, output at 48 kHz, gapless on.
Expected: the recording is continuous across the join.
Actual: about 10 samples of ringing near the Nyquist frequency at the join, up to about 10% of the tone amplitude, and a phase step of 0.7 degrees. No gap. Measured as a residual of 0.44 to 0.47 of the amplitude in three recordings.

Controls: the same audio as one file has no such spot; the two files joined by ffmpeg are bit exact; Tempo at 1.25x has none. v0.6.1 does the same (0.47), so this is not a regression. The same residual appears at the join of the AAC pair.

Suspected cause (read in the code, not proven): in varispeed every track has its own `Resampler` (`src/audio/resample.rs`), whose `finish` pads the end with zeros, and the next one starts from zeros. At 48 kHz or with an output at the track rate the resampler is bypassed.

- Done when: the recorded join of the FLAC pair has no residual above that of the unsplit file.
