# Minor: presets, themes, covers and the seek drag

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Preset names from the file are not checked for blanks or duplicates. A hand-edited preset file may hold two presets of one name or an empty name, and both are kept. Two rows are then highlighted at once, Save changes only the first, Delete removes both, and an empty name is shown as "Presets" and cannot be deleted. In the same way, Reset sets the name "Flat" even when the user has a preset "Flat" with another curve.
   - Where: src/eq_presets.rs:120, src/ui/eq_panel.rs:80
   - Done when: a parse test with a duplicate and a blank name shows that each loaded preset has a unique, non-empty name.

2. A broken theme file switches the running player to Winamp colours. On a reload, `Theme::load` returns the Winamp palette for a missing, unreadable or half-written `colors.toml`, and `handle_theme` applies it over the good theme in use. It lasts until the next file event. The 250 ms debounce hides normal theme switches, so this needs a slow or failed write; only the log tells the reason.
   - Where: src/app/events.rs:759, src/theme.rs:264, src/theme.rs:273
   - Done when: a test reloads with a truncated `colors.toml` and the theme in use stays.

3. A seek drag is applied to the track that replaced the dragged one. Old finding RB39, still in the code. `seek_drag` is a fraction without a track, so if the track ends while the bar is held, the release seeks the next track to that fraction. The drag is dropped only when a frame is drawn without a duration or a playing track.
   - Where: src/ui/main_panel.rs:433
   - Done when: a test holds the bar, changes `app.now` to another track, releases, and sees no `Seek` command.

4. Small file and device work still runs on the UI thread. Old finding RB45, still in the code; task 212 moved other file work but does not name these places. Opening the Audio section lists sound devices, each change of the font path loads and checks that file, and opening File info or pressing Edit parses the song. On a slow or sleeping network mount the window freezes for that time.
   - Where: src/ui/settings.rs:552, src/ui/settings.rs:722, src/ui/info_dialog.rs:167, src/ui/info_dialog.rs:168, src/ui/info_dialog.rs:327
   - Done when: opening File info for a file on a stalled mount still draws frames, or the cost is accepted in writing.

5. A cover replaced under the same path is not reloaded. The texture is keyed by the path alone. Embedded pictures are named by content hash, but a folder cover such as `cover.jpg` is not: after it is replaced, or after one failed decode, the old picture or the empty box stays until a track with another cover is shown.
   - Where: src/ui/cover.rs:118, src/ui/cover.rs:164
   - Done when: a test overwrites the wanted image file, signals a refresh, and gets a texture with the new size.
