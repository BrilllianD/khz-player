# Equalizer: the presets list covers AUTO in the narrowest window

Seen live on 461e2fb (2026-12-28) in a window 280 points wide, rose-pine and osaka-jade: the presets list, shrunk to "…", lies over the right half of the AUTO switch. Reset, Save… and Delete take the rest of the row.

Where: top row of src/ui/eq_panel.rs.
Done when: at 280 points no control of the row covers another, and AUTO takes a click over its whole width.
