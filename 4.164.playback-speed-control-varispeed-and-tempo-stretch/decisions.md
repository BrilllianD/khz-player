## 2026-12-21T11:58:23Z — Bronnikov Aleksandr

phase: -
decision: Speed keys ] faster, [ slower, Backspace reset; 1.25x mark on the main window when speed != 1.0, click resets; speed global and persisted
why: user decision (outline Q1-Q3)
evidence: measured: user answer 2026-12-21 to the 0.6.0 outline questions
result: open

## 2026-12-21T11:58:23Z — Bronnikov Aleksandr

phase: -
decision: If the spike finds no time-stretch crate meeting C8, ship 0.6.0 varispeed only and keep part 2 open; build packages allowed from Ubuntu main/universe and official Arch repos
why: user decision (outline Q8-Q9)
evidence: measured: user answer 2026-12-21 to the 0.6.0 outline questions
result: open

## 2026-12-21T12:10:22Z — Bronnikov Aleksandr

phase: -
decision: Varispeed is encoded as integer resampler rates: k = round(speed * 20), Fft::new(in_rate * k, out_rate * 20); Resampler::new takes the speed instead of a separate with_speed constructor
why: Exact for every 0.05 step with no new dependency; changing new() makes the compiler list every call site, which a forgotten with_speed would not
evidence: measured: cargo test --lib resample, speed_scales_length_and_pitch gives exactly 32000 frames at 1.5x and 96000 at 0.5x from 44100 input
result: open

