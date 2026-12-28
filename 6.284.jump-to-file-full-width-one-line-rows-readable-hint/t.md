# Jump to file: full-width one-line rows, readable hint

From the interface review:

- Problem: the marked row is only as wide as its text, long titles wrap to two lines, and the line
  that explains the keys is very small.
- Evidence: `a-jump.png`, `b-jump.png`; `jump_dialog.rs` uses the small text style.
- Proposal: full-width rows of one line with an ellipsis, and the hint in normal text size.
- Size: small. Could break: PgUp and PgDn, which count rows of a fixed height.

Origin: entry 14 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
