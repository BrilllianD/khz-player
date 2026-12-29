## 2026-12-29T14:41:00Z — Bronnikov Aleksandr

phase: -
decision: library_in_place takes the config as well as the room, and compares whole points
why: It needs show_library and show_eq; the saving code rounds too, so a fractional desktop scale (819.5) stays beside and window.w can never be saved while the library is in place
evidence: measured: trial sweep 1400 to 280 and back at zoom 1 and 2, no saved size changed in place
result: open

## 2026-12-29T14:41:00Z — Bronnikov Aleksandr

phase: -
decision: The playlist keeps its focus flag while the library stands in its place, but gets no keys
why: Opening the library in a floating window passes through in-place frames; clearing the flag would lose the playlist focus. The arrows change the volume meanwhile, as with a hidden playlist
evidence: measured: trial, focus kept after a floating window widened, keys never reached the hidden list
result: open

## 2026-12-29T14:41:00Z — Bronnikov Aleksandr

phase: -
decision: The library is drawn under one fixed egui id in both places
why: Otherwise the focused search field changes its id at 820 points, loses focus, and typed letters act as shortcuts
evidence: measured: trial, typing went on across the limit both ways
result: open

## 2026-12-29T14:41:00Z — Bronnikov Aleksandr

phase: -
decision: PL and Alt+E in place also turn show_playlist on
why: The user decided that they show the playlist again; with it switched off, only closing the library would leave an empty area
evidence: inferred: from the user decision of 2026-12-29
result: open

