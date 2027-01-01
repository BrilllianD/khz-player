# Ctrl or Shift double click in the library replaces the playlist without undo

The playlist panel has the same unguarded check at `src/ui/playlist_panel.rs:781`.

🔴 Ctrl or Shift double click on a library track replaces the playlist. The double click is taken without looking at the modifiers. With tracks in the active playlist, Ctrl+click a library track twice in quick succession on the same spot (select it, then take it back): the first click clears the saved selection (`src/ui/library_select.rs:134`, or line 128 for Shift), so `double_click` returns false, line 1100 yields `Act::Replace`, and `add_library_tracks` clears the playlist and plays the track. A replace records no removal, so Ctrl+Z does not bring the list back, and the next save writes the loss to the database. Replacing on a plain double click is documented (README) and is not questioned here. The playlist has the same unguarded check (src/ui/playlist_panel.rs:781), where the result is only that the row starts to play.

- Where: src/ui/library_panel.rs:968, src/ui/library_panel.rs:1097-1100, src/app/playlists.rs:778-781
- Done when: a panel test that sends two fast Ctrl clicks (and two fast Shift clicks) to one library track row leaves the playlist as it was and the row toggled twice.
