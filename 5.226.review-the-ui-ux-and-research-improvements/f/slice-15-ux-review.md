# UI/UX review of khz-player (yman 226)

Pick entries by number; each one picked becomes a task. Best first: how often a user meets it, then
how much it costs them. Based on a tour of the program at `083fa2e` in a headless box; shots are in
`/tmp/khz-shots/s15/`. Left out: what was declined (radio, lyrics, windowshade, crossfade, skins),
what releases 0.8.0 to 0.10.0 plan, and what an open task covers. Pure alignment faults are in
`slice-15.md`.

The comparison with other players uses `/mem/projects/khz-player/notes/feature-research-2026-11.md`,
which lists its sources. The order is a judgement; there is no usage data behind it.

### 1. An empty library is a dead end
- Problem: a new user opens the library and sees a blank panel. Rescan answers with an error toast,
  "No library folders configured (library_roots in config.toml)". It sends the user to a file,
  although Settings, Library has "Add folder…". A search without hits is blank in the same way.
- Evidence: `f-empty.png`, `h-nomatch.png`; `src/app/playlists.rs:655`; `library_panel.rs::show`
  paints no text for an empty tree.
- Proposal: a hint in the empty tree with the button "Add music folder…" that opens Settings,
  Library. For a search: "Nothing matches" and "Clear search".
- Size: small. Could break: the keyboard focus of the tree when it has no rows.

### 2. Error messages cover the player and explain little
- Problem: in the player alone, two failed downloads cover the time, title, volume and seek bar. The
  text is the raw tool message ("HTTP Error 502: Bad Gateway (caused by <HTTPError 502…"), and it
  does not lead to Downloads, where Retry is.
- Evidence: `b-toasts.png`; toasts are drawn from the top of the window and let clicks through.
- Proposal: show them at the bottom, one plain sentence first ("Download failed: the server did not
  answer"), a "Details" button that opens Downloads.
- Size: medium. Could break: toasts ignore clicks on purpose (test `toasts_let_clicks_through`);
  only the button may take them.

### 3. No visible way to search the playlist
- Problem: Jump to file is reachable only by the key J. A user with 2000 tracks who does not know
  the key scrolls. Jump also shows at most 200 hits and does not say so.
- Evidence: `a-full.png` has no search control; `jump_dialog.rs`, `MAX_SHOWN = 200`. The feature
  note (line 48) names Jump as the only search over a playlist.
- Proposal: a small search button in the playlist's tab row with the hint "Jump to file (J)", and the
  line "200 of 1340 shown" in the dialog.
- Size: small. Could break: the tab row is tight at 560 points with large text.

### 4. Controls are almost invisible in a light theme
- Problem: slider rails and off switches have nearly the colour of the panel. The equalizer looks
  like loose knobs, and it is hard to see that SHUF or AUTO can be pressed.
- Evidence: `a-full.png`, light theme: rail `#F2E9E1` on `#E1DBD5`, a contrast of about 1.15 to 1.
  WCAG 2.2 asks for 3 to 1 for the parts that identify a control
  (https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html).
- Proposal: derive rail and off-switch outline from the theme with a least contrast. Open task 265
  covers only pressed and focused buttons.
- Size: medium. Could break: the look of every theme, so compare several before and after.

### 5. Deleting a playlist cannot be undone
- Problem: removed tracks come back with Ctrl+Z, a deleted playlist does not. The question before it
  shows two equal buttons, the deleting one first.
- Evidence: `k-confirm.png`; `confirm_dialog.rs`; deleting a list drops its undo entries. GNOME's
  guidelines ask for a question or an undo, and prefer undo because people click questions away
  (https://developer.gnome.org/hig/patterns/feedback/dialogs.html).
- Proposal: keep the deleted list in the undo stack and show "Playlist deleted, Ctrl+Z to undo".
  Name the action on the button and give it the warning colour.
- Size: medium. Could break: the list numbers held by the undo stack and by the running track.

### 6. Long titles are cut without a sign
- Problem: a long title stops at the edge in mid-letter. There is no ellipsis and, in
  the playlist, no way to read the rest except File info. Library tracks do have a tooltip.
- Evidence: `a-long.png` (row 12), `j-tracks.png`; `playlist_panel.rs` sets no hover text on rows.
- Proposal: an ellipsis, and the full text in a tooltip when it was cut.
- Size: small. Could break: drawing speed of long lists and the row effects, which paint the same text.

### 7. File info and the row menu lead nowhere
- Problem: a user who finds a wrong file cannot get to it. File info shows the path but cannot copy
  it; neither it nor the row menu opens the folder.
- Evidence: `a-info.png`; `info_dialog.rs` has only Close.
- Proposal: "Copy path" and "Open folder" in both places.
- Size: small. Could break: nothing in playback; opening a folder needs a file manager, so its
  absence must give a message.

### 8. Changing the volume by key gives no number
- Problem: the arrow keys move the volume by 2 percent, but the value is shown only when the mouse
  rests on the bar.
- Evidence: `l-volhover.png` ("Volume 0%" only on hover). Seeking by key already shows a popup
  (`l-seek.png`).
- Proposal: the same one-second popup over the VOL bar for keys and the mouse wheel.
- Size: small. Could break: two popups at once when seeking and changing the volume together.

### 9. The library does not work in a narrow tile
- Problem: in a tiled half or third of a screen the library takes most of the window and the player
  loses its buttons.
- Evidence: `g-tile.png` (400 points). After `slice-15.md` 140 points remain for the player there.
- Proposal: under 820 points, show the library in place of the playlist, below the player, instead of
  beside it.
- Size: large. Could break: saved widths, keyboard focus between the panels, dragging rows.

### 10. Actions of the playlist hide behind ADD, REM, SEL, MISC, LIST
- Problem: a user who never used Winamp has to open five menus to find "Sort by artist" (MISC) or
  "Import" (LIST). "Clear playlist" stands with the cleaning actions, close to a wrong click.
- Evidence: `playlist_panel.rs::footer`; menu shots in `m1.png` to `m17.png`.
- Proposal: keep the names, add a tooltip that says what is inside, and set shortcuts at the right
  edge of the menu instead of in brackets in the text.
- Size: small. Could break: the width of menus at large text sizes.

### 11. Downloads shows addresses and cut errors
- Problem: a failed row reads "failed: [generi…" beside a long address. The reason is behind
  Details or a tooltip.
- Evidence: `b-jobs2.png`, `a-jobs.png`; the state column is 130 points wide.
- Proposal: title on the first line, address dim, the reason in full on a second line for failed rows.
- Size: medium. Could break: the row height while a download runs, and the fit in small windows.

### 12. Nothing shows that a dialog scrolls
- Problem: in a low window About ends in the middle of a list, and only a cut line hints that the
  tools and keys follow.
- Evidence: `b2-about.png`: no scroll bar while the mouse is elsewhere.
- Proposal: a thin bar that is always visible while there is more to see.
- Size: small. Could break: content width, so the columns must keep room for the bar.

### 13. The panel switches have no tooltip, and the key list is hard to find
- Problem: the transport buttons name their keys in a tooltip, but EQ, PL and LIB explain neither
  themselves nor Alt+G, Alt+E, Alt+L. The list of keys is behind F1, named only in the tooltip of the
  version number.
- Evidence: `main_panel.rs:337-355` (no hover text), `main_panel.rs:103`.
- Proposal: tooltips such as "Library (Alt+L)", and "Keys: F1" in the hint of the empty playlist.
- Size: small. Could break: the texts must come from the binding table, or they will go out of date.

### 14. Jump to file is hard to read
- Problem: the marked row is only as wide as its text, long titles wrap to two lines, and the line
  that explains the keys is very small.
- Evidence: `a-jump.png`, `b-jump.png`; `jump_dialog.rs` uses the small text style.
- Proposal: full-width rows of one line with an ellipsis, and the hint in normal text size.
- Size: small. Could break: PgUp and PgDn, which count rows of a fixed height.

### 15. A track without a cover leaves an empty box
- Problem: with no cover the reserved space stays empty and looks like a loading fault.
- Evidence: `a-full.png`.
- Proposal: a dim note symbol in the box, or give the space to the running title.
- Size: small. Could break: the title must not jump when the cover arrives a moment later.
