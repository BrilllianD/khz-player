# Playlist panel: right-button drag reorders, old scroll offset, hidden active tab

🟡 A drag with the right or middle button reorders the playlist. `drag_started()` is true for any button and the drop waits for any release. A right click during which the pointer moves more than egui's click distance (6 points) does not open the menu. When the pointer also passes the middle of a neighbouring row, or the selection is scattered, the release moves the rows, and a reorder is not in the undo stack.

🟡 A list that was emptied opens at its old offset when filled again. For an empty list the function returns before the scroll area is shown, so the stored offset stays. Clear a list scrolled to its end, then add files without playing: nothing sets `scroll_to`, and the new tracks open at the old offset, clamped to the end. Undo and play do set it.

🟡 The active tab is not scrolled into view when it changes. `scroll_to_me` runs only after the text size changed. With more tabs than fit, Ctrl+PgDn / Ctrl+PgUp, a new list or a restored list can make a tab active that is outside the visible strip, so nothing shows which list is open.

🔵 The first save of a list throws away its scroll position. The state root of a list is `("pl-new", index)` until the delayed save gives it a database id, then `("pl-db", id)`. Add a large folder to a new list and scroll: when the save runs (1 s after the last change, 10 s at most, `src/app/persist.rs:7-9`), the list jumps to the top, and a drag or an open row menu is dropped. The next unsaved list at that index inherits the old state.

🔵 "Crop" with nothing selected empties the playlist. The entry is always enabled, and with an empty selection the inverse is every row, so the list is emptied without a question, while Clear asks for one. Ctrl+Z restores it.

- Where: src/ui/playlist_panel.rs:771, src/ui/playlist_panel.rs:968; src/ui/playlist_panel.rs:622-656, src/app/playlists.rs:289-292; src/ui/playlist_panel.rs:282-284; src/ui/playlist_panel.rs:337-342, src/library/db.rs:555; src/ui/playlist_panel.rs:1253-1259, src/playlist.rs:367-372
- Done when:
  - a rig test that drags a row with the secondary button leaves the order unchanged; `Rig::drag` uses only the primary button today.
  - a rig test scrolls down, clears, adds as many tracks again, and finds row 1 in view.
  - a test with more tabs than fit switches lists by the key and finds the active tab wholly in view. `active_tab_stays_in_view` (1743) changes only the text size, so its name promises more than it proves.
  - a rig test scrolls an unsaved list, gives it an id, and finds the same offset in the next frame. `row_ids_follow_list_and_row_not_screen_position` (1506) does not cover the change from unsaved to saved.
  - with no selection the entry is disabled or does nothing, and a test holds it; the present tests crop only with a selection.
