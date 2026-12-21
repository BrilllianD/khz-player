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

## 2026-12-21T12:10:22Z — Bronnikov Aleksandr

phase: -
decision: snap_speed clamps to SPEED_MIN before rounding, so 0.37 snaps to 0.5, not the 0.35 written in slice-01 Task 1 step 1
why: C2 in outline-constraints.md fixes clamp-then-round; 0.35 is below the 0.5 minimum and unreachable under that rule, so the plan's expected value was inconsistent
evidence: measured: cargo test --lib audio::tests::snap_speed_clamps_rounds_and_rejects_non_finite passes with 0.5
result: open

## 2026-12-21T12:10:22Z — Bronnikov Aleksandr

phase: -
decision: The publish-after-rebase rule has no deterministic unit test: storing shared.speed before respeed keeps the step 5 checks green
why: respeed reads only self.speed, and the published value is read by the UI outside these unit tests; a thread-based sampler would race on scheduling
evidence: inferred: planted store-order defect, cargo test --lib engine::tests::set_speed stayed 2 passed; reported as a concern
result: open

## 2026-12-21T13:32:42Z — Bronnikov Aleksandr

phase: -
decision: Tempo gapless: a same-rate successor takes over the predecessor's Stretcher and Resampler (no finish/reset); its mark is out_end + round(fed*out/(in*tempo)) - emitted
why: finish+reset per track gives a ~60 ms window dip at every gapless boundary in Tempo; carrying the chain keeps one continuous stream
evidence: inferred: stretch.rs finish pads zeros and reset restarts the STFT history; slice-04 report: input/output latency 2880 frames at 48 kHz
result: open

## 2026-12-21T13:32:42Z — Bronnikov Aleksandr

phase: -
decision: Tempo chain only when mode is Tempo and speed != 1.0; at 1.0 a mode change only stores the mode
why: at 1.0 both modes are the same output; avoids stretcher latency, CPU and a needless flush
evidence: inferred: C2 no-op rule for an unchanged speed
result: open

## 2026-12-21T13:32:42Z — Bronnikov Aleksandr

phase: -
decision: In Tempo, ReplayGain scales decoded frames before the stretcher, not buf after the resampler
why: C8 order; a carried chain would otherwise apply the successor's gain to the predecessor's held tail
evidence: inferred: engine.rs scale on buf at fill end
result: open

