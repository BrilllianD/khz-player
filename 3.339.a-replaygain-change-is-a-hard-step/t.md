# A ReplayGain change is a hard step

🟡 A ReplayGain change in the middle of a track is a hard step. The gain is read once per packet and multiplied in without a ramp, so a change steps the waveform at a packet border. When the file rate equals the device rate at speed 1.0, the resampler is bypassed and nothing smooths the step. It happens when the user changes the ReplayGain mode or preamp in the settings, and also on a shuffle toggle in Auto mode, which switches between album and track gain (src/app/playback.rs:428-444). A change of several dB at a loud moment can click. Volume, balance, pause and EQ changes all ramp.

- Where: src/audio/engine.rs:1366, src/audio/chain.rs:101-103
- Done when: a test plays a 48 kHz sine on the 48 kHz engine, switches `rg_mode` from off to a track gain of -12 dB, and finds no sample-to-sample jump larger than the sine itself makes. It would fail now.
