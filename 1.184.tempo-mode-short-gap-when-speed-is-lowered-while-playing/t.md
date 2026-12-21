# Tempo mode: short gap when speed is lowered while playing

Hand check S5 (0.6.0, build f88dab0): Speed mode Tempo, lowering the speed with `[` (or the slider) while playing gives a short audible gap. Raising the speed is clean. Varispeed not reported. Cause not yet found; likely the per-change Stretcher rebuild (src/audio/engine.rs set_speed / TempoChain) losing or not prefilling buffered output when the output rate drops below input. Blocks the 0.6.0 release.
