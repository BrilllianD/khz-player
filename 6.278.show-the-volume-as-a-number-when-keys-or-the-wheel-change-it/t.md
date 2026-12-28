# Show the volume as a number when keys or the wheel change it

From the interface review:

- Problem: the arrow keys move the volume by 2 percent, but the value is shown only when the mouse
  rests on the bar.
- Evidence: `l-volhover.png` ("Volume 0%" only on hover). Seeking by key already shows a popup
  (`l-seek.png`).
- Proposal: the same one-second popup over the VOL bar for keys and the mouse wheel.
- Size: small. Could break: two popups at once when seeking and changing the volume together.

Origin: entry 8 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
