# Row number is cut at the left edge in short playlists

In a playlist of fewer than 10 rows the first digit of the row number touches the left edge of the row, about 1 px is lost at text size 12; the cursor outline crosses it. `RowMetrics::num_width` (src/ui/playlist_panel.rs) counts the digits and half a font size of room, but not the dot. Seen live at 6ad91f1; the width formula is older than the row look slice.

Done when the number and its dot fit the column at text sizes 9 to 24 for lists of 9, 99 and 1000 rows, and the existing width test is updated.
