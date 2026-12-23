## 2026-12-22T20:43:23Z — Bronnikov Aleksandr

phase: -
decision: respeed and switch_output keep both the prefetched decoder and an open in flight (no prefetch_gen bump); restart_at's stop() on a chain error still cancels
why: next is an unread Decoder independent of speed and output rate; the chain is built at switch_to_next
evidence: inferred: open_current builds the chain from self.speed and self.out_rate at switch time; respeed_in_place already keeps the prefetch
result: open

## 2026-12-23T00:09:10Z — Bronnikov Aleksandr

phase: -
decision: Gapless key check uses a 1.5 s predecessor, not the planned 1 s
why: with 1 s the engine is already in the gapless window at the output switch, so the command would not test a prefetched successor
evidence: measured: 'command 2: already in the gapless window' with 48000 frames; green with 72000
result: open

## 2026-12-23T00:30:23Z — Bronnikov Aleksandr

phase: -
decision: Slice 11: ReplayGain moves into Chain adapters (process/finish/drain take gain; varispeed scales after the resampler, Tempo before the stretcher)
why: fill must have no tempo branch (C5); a gain_before_dsp query would keep one
evidence: inferred: engine.rs fill 1016-1086 at 6c421ef applies gain per mode
result: open

## 2026-12-23T00:30:23Z — Bronnikov Aleksandr

phase: -
decision: Slice 11 key check compares engine output bit for bit to a reference pipeline built from Decoder, Stretcher and Resampler
why: proves numbers unchanged without golden hashes from an old checkout
evidence: inferred: same chunk sequence and float expressions give identical bits
result: open

