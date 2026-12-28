# Window width goes stale while the library is shown narrower than saved

Found by the review of slice 15 (F1), read in the code, not run; older than that slice.

`remember_window` in `src/app/persist.rs` takes the main width as window width minus the SAVED library width. While a narrower library is shown (window under saved library + 560), that is under 560, so `window.w` is not updated. Example: library 420, window shrunk to 820 (260 + 560 shown): the next start asks for at least 980. A panel toggle or scale change calls `resize_window` and also widens the window.

Done when: a window closed at 820 with the library open opens at 820, and a toggle keeps its width; a test covers both. Way: store the main width as shown, or the total width.
