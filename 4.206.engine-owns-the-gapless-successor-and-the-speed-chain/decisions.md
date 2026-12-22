## 2026-12-22T20:43:23Z — Bronnikov Aleksandr

phase: -
decision: respeed and switch_output keep both the prefetched decoder and an open in flight (no prefetch_gen bump); restart_at's stop() on a chain error still cancels
why: next is an unread Decoder independent of speed and output rate; the chain is built at switch_to_next
evidence: inferred: open_current builds the chain from self.speed and self.out_rate at switch time; respeed_in_place already keeps the prefetch
result: open

