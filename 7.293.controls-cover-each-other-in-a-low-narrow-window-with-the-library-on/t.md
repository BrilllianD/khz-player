# Controls cover each other in a low narrow window with the library on

Seen by the manual test of 0.7.2, the same in 0.7.1.

- Steps: equalizer on, window 400x400 or 400x605 points, Alt+L.
- Actual: the library stays at the right (documented for a low window), so the player gets about 140 points. EQ, PL and LIB cover the volume bar, SHUF and REP cover the kbps line, the transport is cut. Alt+L restores the view.
- Expected: nothing covers anything else. Possible: in such a window the library takes the place of the equalizer too, or the player keeps its width and the library is cut.
- Screenshots: ~/.claude/plans/khz-0.7.2/manual-test-files/M2-*.png
