# Ellipsis and tooltip for cut titles

From the interface review:

- Problem: a long title stops at the edge in mid-letter. There is no ellipsis and, in
  the playlist, no way to read the rest except File info. Library tracks do have a tooltip.
- Evidence: `a-long.png` (row 12), `j-tracks.png`; `playlist_panel.rs` sets no hover text on rows.
- Proposal: an ellipsis, and the full text in a tooltip when it was cut.
- Size: small. Could break: drawing speed of long lists and the row effects, which paint the same text.

Origin: entry 6 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
