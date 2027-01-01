# Minor: seams inside `app`

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Two styles of config write inside `app`. These sites assign `self.cfg.*` and rely on a later `mark_cfg()`, while others (src/app/mod.rs:1118, src/app/playback.rs:386) use `update_cfg`. The panel toggles (src/app/mod.rs:954-973) are saved only because `resize_window` marks the config. This is old AB30, still present; the guard test covers only `src/ui`.
   - Where: src/app/mod.rs:1025, src/app/mod.rs:1029, src/app/mod.rs:789, src/app/mod.rs:1136, src/app/playback.rs:344, src/app/playback.rs:429, src/app/transport.rs:212, src/app/eq.rs:14
   - Done when: the `cfg_writes` test in src/app/persist.rs also scans `src/app` and passes, with the session and window keys in persist.rs as the only exceptions.

2. The database path is read twice at start and is missing from `Parts`. `new` opens `db::default_path()` and `build` reads the same global again for `db_path`, which the jobs use. `Parts` carries the connection without its path, so tests must set `app.db_path` after `for_test`. This is the rest of old AB29. It is no risk to user data, because tests have no project directories.
   - Where: src/app/mod.rs:497, src/app/mod.rs:622
   - Done when: `grep -n "db::default_path" src/app/mod.rs` shows one hit, in `App::new`.

3. The loaded library is replaced by hand in three places. Each site assigns `library`, adds one to `library_gen` and then has to refresh the playlists. Both fields are `pub`, so nothing ties them together. The cost is locality: a new site that misses the generation leaves the library views on old data. All three sites are correct today.
   - Where: src/app/events.rs:480, src/app/downloads.rs:716, src/app/tag_edit.rs:305
   - Done when: `grep -rn "library_gen += 1" src/app` shows one production hit, in a method that all three sites call.

4. `app` still depends on panel code in `ui`. This is old AY17, smaller but still in the code. Window sizes come from `ui::library_w`, `ui::in_place_h` and `playlist_panel::min_height`, key routing builds `library_panel::Spec`, and playlists.rs resets a row animation type. Task 210 was closed on the check that only `UiState` field types remain, which no longer holds. The cost is locality: `app` and `ui` depend on each other, so a layout change in a panel is also a change in window saving.
   - Where: src/app/mod.rs:308, src/app/mod.rs:322, src/app/mod.rs:1076, src/app/mod.rs:1155, src/app/mod.rs:1199, src/app/persist.rs:127, src/app/persist.rs:135, src/app/playlists.rs:4
   - Done when: `grep -rnE "(^|[^e])ui::" src/app --include=*.rs`, without tests, returns only `UiState` field types and `ui::show`, or the accepted exceptions are written in docs/design.md.

5. mod.rs, events.rs and persist.rs hold unrelated implementations. The desktop opener and the loudness start sit in mod.rs. Window geometry is split between mod.rs (303-353, 1140-1167) and about half of persist.rs (66-208), which is named for saving. The opener and the window code each have their own state and few callers, so they would move without a new seam.
   - Where: src/app/mod.rs:890, src/app/mod.rs:1252, src/app/mod.rs:730, src/app/mod.rs:303, src/app/persist.rs:66
   - Done when: the opener and the window and zoom code each live in one file under `src/app`, and persist.rs contains no `ViewportCommand`.

6. MPRIS track metadata is built in two places. Old AY8 was fixed with `mpris_track`, but `publish_opening` builds `MprisUpdate::Track` again, only with no length. A new metadata field has to be added twice.
   - Where: src/app/opening.rs:143, src/app/events.rs:387
   - Done when: `MprisUpdate::Track {` is constructed at one production site in `src/app`.

7. Playlist edits and tab switches rely on a call-after rule. `playlists` and `active` are `pub`. The drag in the panel edits the list directly and must then call `after_playlist_edit`, and the tab click repeats the two lines of `Action::NextPlaylist` (old AB48, still present). No caller misses the call today.
   - Where: src/ui/playlist_panel.rs:971, src/ui/playlist_panel.rs:318, src/app/mod.rs:1067
   - Done when: the drag and the tab click each call one `App` method, and `src/ui` contains no `app.active =`.

8. `Action` carries two relative seeks in different units. `SeekRel(i64)` is in milliseconds and `SeekOrNext(i64)` in microseconds, with the conversion in `dispatch`. Old AB31, still present.
   - Where: src/shortcuts.rs:18, src/shortcuts.rs:66, src/app/mod.rs:1044
   - Done when: both variants use one unit, or the unit is in the type.

9. `plays_as_video` tests the video switches twice. The early return already covers a disabled or failed video backend, and the same two values then go to `backend_for`, where they are always true. Old AB32, still present.
   - Where: src/app/transport.rs:316, src/app/transport.rs:322
   - Done when: each switch is read once in `plays_as_video`.

10. Toasts are found again by their text. A toast is a bare tuple, so the undo of a deleted list compares the whole message and the speed mode switch compares a prefix. Changing the wording on one side stops the removal without an error.
   - Where: src/app/playlists.rs:606, src/app/playback.rs:424
   - Done when: a toast carries a kind, and neither site compares message text.

11. The docs say scans and upserts never overlap, and they can. Both texts say that scans, upserts and tag runs never overlap. `request_scan` (src/app/playlists.rs:841) starts a scan while an upsert runs, and src/app/downloads.rs:715 handles exactly that case by owing a reload. The behaviour is safe, but a maintainer who trusts the sentence could remove that check.
   - Where: docs/design.md:263, src/app/tag_edit.rs:1
   - Done when: both texts say that only tag runs exclude the other two, or `request_scan` also waits for an upsert.

12. Stale comments about finished work. The comment on `Modals` waits for task 208, which is closed, and keeps an `#[expect(unused_imports)]` re-export alive. Two comments still place MPRIS "in Slice 3" (old AB33).
   - Where: src/app/mod.rs:50, src/app/playback.rs:370, src/shortcuts.rs:85
   - Done when: `grep -rn "Slice 3\|yman 208" src` returns nothing and the unused re-export is removed or used.
