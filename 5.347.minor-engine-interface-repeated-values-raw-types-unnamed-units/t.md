# Minor: engine interface, repeated values, raw types, unnamed units

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. The volume step is written in four places, one of them the video module. The step `0.02` is a literal in the mpv window keys, the main key table, the help rows and the mouse wheel. This costs locality: a change in one place leaves the video window or the wheel on the old step, and no test compares them. Speed already does this right, as `SpeedDelta(i8)` counts steps and only the app knows their size.
   - Where: src/video/events.rs:18, src/video/events.rs:19, src/shortcuts.rs:102-106, src/shortcuts.rs:214-215, src/ui/main_panel.rs:345
   - Done when: the size of a volume step is written once, and the window keys, the key table and the wheel refer to it.

2. The speed grid is written four times. `SPEED_STEP` is 0.05, while `snap_speed`, `Resampler::new` and `rate_of` each write 20. This costs locality: with another step the resampler would play at a speed other than the one shown. It is old finding AB25, still there, and `rate_of` is one more copy.
   - Where: src/audio/mod.rs:76, src/audio/mod.rs:85, src/audio/resample.rs:10, src/audio/resample.rs:32, src/mpris.rs:490
   - Done when: the denominator is defined once and the other three places use it.

3. The ReplayGain mode crosses the interface as a raw `u8`. `set_replay_gain(mode: u8, ..)` takes `RG_*` codes, and any other value acts like `RG_TRACK`, so a wrong code is never refused. `SpeedMode`, which crosses the same interface, is an enum. This is old finding AB24, still there.
   - Where: src/audio/shared.rs:9-12, src/audio/mod.rs:528, src/app/playback.rs:463
   - Done when: `set_replay_gain` takes an enum of the three resolved modes and the codes are private to `shared.rs`.

4. `PlayerSetup` repeats 13 builder calls so that a test can record them. The trait and its adapter are about 70 lines of pass-through methods. They prove the published identity and capabilities, but cost locality, as each new property needs three edits.
   - Where: src/mpris.rs:628, src/mpris.rs:644
   - Done when: identity and capabilities are one plain value that the test compares, applied to the builder in one function.

5. The speed mode has two names across the two players. The engine takes `SpeedMode`, while `MpvPort::set_speed` takes `pitch_correction: bool`, so the app converts in two places. This costs leverage: a third mode would not fit the port. It is old finding AB27, still there.
   - Where: src/video/mod.rs:25, src/app/player.rs:294, src/app/transport.rs:531
   - Done when: `MpvPort::set_speed` takes `SpeedMode`.

6. The end of the decoded audio is computed inline three times. `pushed_total + (buf.len() - buf_pos) / 2` anchors the clock and the gapless marks, and each copy must stay the same. This costs locality. It is old finding AB22, still there.
   - Where: src/audio/engine.rs:1082, src/audio/engine.rs:1160, src/audio/engine.rs:1420
   - Done when: the expression is one named method of the engine.

7. Comments cite contract numbers and slices that no document in the repository defines. "C1", "C2", "C3", "C6" and "Slice 3" come from old plans. "C7" means the cover in one file and a group id in another.
   - Where: src/app/transport.rs:94, src/audio/engine.rs:382, src/audio/engine.rs:394, src/audio/engine.rs:1062, src/audio/engine.rs:1085, src/mpris.rs:45, src/mpris.rs:481, src/app/playback.rs:370, src/shortcuts.rs:85, src/app/mod.rs:203, src/ui/library_panel.rs:809
   - Done when: the comments state the rule itself, and no `C<n>` or `Slice <n>` reference is left in `src`.

8. The comment on `Engine::mode` says that it drives mpv. The engine never talks to mpv; the app does. This is old finding AB23, still there.
   - Where: src/audio/engine.rs:116
   - Done when: the comment names only the chain.

9. `MprisAction::Seek` does not name its unit. The value is in microseconds, while `Command::SeekRelMs` and `seek_rel` take milliseconds as the same `i64`. `SetPosition` below it does name its unit.
   - Where: src/mpris.rs:57-58
   - Done when: the comment or the name says microseconds.
