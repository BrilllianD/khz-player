## 2026-12-29T13:33:25Z — claude

User, 2026-12-29: while the library stands in the playlist's place, PL and Alt+E close the library.

## 2026-12-29T14:45:45Z — claude

Plan: ~/.claude/plans/khz-0.7.2/slice-8.md. Defaults: no message when a track is added from the library in place; undo, playlist switching and dropped files still act on the unseen playlist, as with a hidden one.

## 2026-12-29T15:10:14Z — claude

Done in 6981b34, 298a597, c259c3d and 553e3b7. Under 820 points the library stands in the playlist's place below the player and the equalizer when the window is high enough; PL and Alt+E close it there. Defaults taken: no message when a track is added from the library in place; undo, playlist switching and dropped files act on the unseen playlist; PL in place also turns the playlist on when it was off; the library takes the keys only after a click or Ctrl+F. Checked by tests at every width from 280 to 1400 points; not yet looked at in a real window (manual test of the release follows).

