# Minor: engine and chain, successor, positions, silent errors

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. A new successor inside the gapless window does not replace the old one. `PrefetchNext(None)` revokes a successor that is already in the ring, but `PrefetchNext(Some(other))` only prefetches `other` behind it. If the user queues or moves a track in the last 0.3 s, the old successor plays first. The app follows correctly, because it keeps every announced token. However, docs/design.md:161 describes only the `None` case, and no test fixes the behaviour for another path.
   - Where: src/audio/engine.rs:1240-1276
   - Done when: a test sends `PrefetchNext(Some(c))` while `b` waits behind the mark and asserts the chosen order, and the design text names it.

2. The position after a failed restart ignores what the chain still holds. When the seek after a speed or output change fails, playback goes on at the decoder position, which is computed from the frames already put out. The input still inside the resampler or stretcher is not counted, so the clock then runs behind the sound by that amount until the next seek. The test `set_output_after_failed_seek_resumes_at_decoder_position` uses the same formula as the code, so it cannot show this.
   - Where: src/audio/engine.rs:1160-1166
   - Done when: a test in Tempo at 1.5x makes the restart seek fail and compares the clock with the content that is heard, as `tempo_chained_in_place_changes_across_rates` does.

3. The shown speed stays old through a pause right after a change (old RB80, still shows). In Tempo an in-place speed change is published only when its first frame is played, at least one ring later. A pause inside that time stops the clock short of the mark, so the speed mark in the main panel (src/ui/main_panel.rs:200) shows the old speed for the whole pause. The speed keys are not affected, because they step from the config.
   - Where: src/audio/engine.rs:395-407, src/audio/engine.rs:1095-1100
   - Done when: a test sends `SetSpeed(1.45)` and then `Pause` at 1.5x in Tempo and finds the new speed published, or the design names the delay.

4. The UI can read a position from two generations (old RB83, still shows). `position` loads the frame count, the output rate and the speed as separate atomics. A re-anchor between the loads gives one wrong value, which can also reach MPRIS or the saved resume point. Nothing closes this window.
   - Where: src/audio/mod.rs:484-490
   - Done when: the read repeats while a generation counter changes, or a comment states that one wrong frame is accepted.

5. A chain error ends the track without telling the user. If the resampler fails or cannot be rebuilt in the middle of a track, the engine logs a warning and sets the end of the track. The decode error arm just below also sends `Event::Error`. Here the track is cut short and the player moves on without a message. Resampler errors are not expected with valid rates, so the risk is low.
   - Where: src/audio/engine.rs:1383-1389
   - Done when: both arms send the same `Event::Error` with the path.

6. Repeated blocks (old RB84, partly still shows). The output frame at the end of `buf` is computed by the same expression in three places. The tests count the longest silent run with their own loop in at least seven places.
   - Where: src/audio/engine.rs:1082, src/audio/engine.rs:1160, src/audio/engine.rs:1420; tests: src/audio/engine.rs:4241, 5107, 5181, 5282, 5697, 5965, 7255
   - Done when: an `out_end()` method and one `longest_silence` test helper replace the copies.
