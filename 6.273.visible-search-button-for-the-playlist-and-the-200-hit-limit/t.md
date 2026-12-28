# Visible search button for the playlist, and the 200-hit limit

From the interface review:

- Problem: Jump to file is reachable only by the key J. A user with 2000 tracks who does not know
  the key scrolls. Jump also shows at most 200 hits and does not say so.
- Evidence: `a-full.png` has no search control; `jump_dialog.rs`, `MAX_SHOWN = 200`. The feature
  note (line 48) names Jump as the only search over a playlist.
- Proposal: a small search button in the playlist's tab row with the hint "Jump to file (J)", and the
  line "200 of 1340 shown" in the dialog.
- Size: small. Could break: the tab row is tight at 560 points with large text.

Origin: entry 3 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
