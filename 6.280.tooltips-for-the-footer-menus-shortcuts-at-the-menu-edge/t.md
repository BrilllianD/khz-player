# Tooltips for the footer menus, shortcuts at the menu edge

From the interface review:

- Problem: a user who never used Winamp has to open five menus to find "Sort by artist" (MISC) or
  "Import" (LIST). "Clear playlist" stands with the cleaning actions, close to a wrong click.
- Evidence: `playlist_panel.rs::footer`; menu shots in `m1.png` to `m17.png`.
- Proposal: keep the names, add a tooltip that says what is inside, and set shortcuts at the right
  edge of the menu instead of in brackets in the text.
- Size: small. Could break: the width of menus at large text sizes.

Origin: entry 10 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
