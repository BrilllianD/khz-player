# Shuffle skips every row before a queued or picked one

🟡 Shuffle: playing a queued row, or a picked row, skips every row before it in the shuffle order. `sync_shuffle_pos` moves the shuffle cursor to the slot of the played row, and nothing remembers the unplayed rows between the old and the new slot. Example: order `[0,3,5,1,2,4]`, row 0 plays, row 4 is queued. Row 4 plays, then `next` with Repeat Off returns `None` at line 730, and playback stops with rows 3, 5, 1 and 2 never played. With Repeat All those rows are lost for the round. The test `queue_overrides_linear_and_shuffle` (src/playlist.rs:1476) does not show it, because its shuffle order is first built after the queue is empty. That test states on purpose that playback continues from the slot of the last queued row, so the fix has to change its assertion.

- Where: src/playlist.rs:644, reached from src/playlist.rs:702 (queue) and src/playlist.rs:775 (double click, Enter, jump dialog)
- Done when: a test builds the order with one shuffled `next`, queues the row in the last slot, and then sees every other unplayed row exactly once with Repeat Off.
