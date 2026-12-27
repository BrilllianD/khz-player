# Filter and band kill in the DJ panel

One-knob low-pass/high-pass and low, mid, high kill in the output callback, next to the EQ (src/audio/dsp.rs, atomics in Shared).
- Done when: both are heard at once, neutral settings change no sample, and the callback takes no lock and allocates nothing.
