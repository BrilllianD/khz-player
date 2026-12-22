# Playlist edits, sorts and the queue rules live in App and Playlist

The footer menus sort inline and confirm's ClearPlaylist calls `p.clear()` from the UI, each
then calling `after_playlist_edit` (AY19). The queue-refused block is repeated three times in
playlists.rs (RY5). Cursor stepping is implemented three times and already differs on an empty
cursor (AY18).

- Strength: Strong (AY18, AY19)
- Where: `src/ui/playlist_panel.rs:484,531-566`, `src/ui/confirm_dialog.rs:21-29`,
  `src/app/playlists.rs:332-376`, `src/ui/library_panel.rs:611`, `src/ui/jump_dialog.rs:48`,
  `src/playlist.rs:373`
- Done when: sorts and clear are `Playlist` or `App` methods with tests and playlist_panel.rs has
  no `sort_by`; one helper holds the refuse, toast and adopt rule; one function computes the
  target row of a `Move`, used by all three sites.
