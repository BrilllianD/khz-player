# Minor: playlist and library panels, search, scrolling, dragging

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Search does not match composed and decomposed characters. RB38 of the 2026-12-22 review is still present. Both sides are only lowercased, so a tag stored decomposed ("é" or "й" as two code points) is never found by the composed letter that the keyboard types.
   - Where: src/ui/search.rs:4-10, src/ui/library_panel.rs:134-144
   - Done when: a test in `search.rs` matches a composed query against a decomposed text, and the other way round.

2. Ids of opened groups are never dropped. `Cache.open` keeps the ids of groups that have left the library. The growth is limited by what the user opened in one session, and a group that comes back is open again.
   - Where: src/ui/library_panel.rs:82
   - Done when: a reload removes ids that no longer exist, or a comment says that keeping them is meant.

3. Work in every frame that grows with the list. The durations of all tracks are summed twice a frame and those of the selection once. The tip of Rescan is built as a string each frame even when it is not shown. `multi` walks a selection hidden by the search, with a linear `ids.contains` for each group key. The tests on cost per frame count painted shapes and laid out texts, so they do not see this.
   - Where: src/ui/playlist_panel.rs:194, src/ui/playlist_panel.rs:1145, src/ui/playlist_panel.rs:1152, src/ui/library_panel.rs:330, src/ui/library_panel.rs:821-826, src/ui/library_panel.rs:918
   - Done when: the totals are kept with the list or computed once a frame, and the tip is built only on hover.

4. Edge scrolling depends on the frame rate. A drag near the edge scrolls 6 points per frame, so a 144 Hz screen scrolls more than twice as fast as a 60 Hz one.
   - Where: src/ui/playlist_panel.rs:937, src/ui/playlist_panel.rs:939
   - Done when: the step is a speed multiplied by the frame time.

5. Escape does not cancel a row drag. egui ends its own drag on Escape, but the flag of the panel stays set until the release, so the rows are still moved.
   - Where: src/ui/playlist_panel.rs:666-681, src/ui/playlist_panel.rs:964-975
   - Done when: a rig test presses Escape during a drag, releases, and finds the order unchanged.

6. Two copies of the nearest edge rule and of the click rules. `nearest_offset` is `scroll_target` in its `Nearest` mode with a fixed row height. `Selection::click` and `Playlist::click` carry the same Ctrl and Shift rules, each with its own near-equal table of tests, so a change to one can miss the other.
   - Where: src/ui/library_panel.rs:857-867, src/ui/playlist_panel.rs:1033-1048, src/ui/library_select.rs:110, src/playlist.rs:578-598
   - Done when: `nearest_offset` calls the shared function; for the click rules, one table of cases runs against both.
