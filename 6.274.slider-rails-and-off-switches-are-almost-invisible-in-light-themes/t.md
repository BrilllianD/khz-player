# Slider rails and off switches are almost invisible in light themes

From the interface review:

- Problem: slider rails and off switches have nearly the colour of the panel. The equalizer looks
  like loose knobs, and it is hard to see that SHUF or AUTO can be pressed.
- Evidence: `a-full.png`, light theme: rail `#F2E9E1` on `#E1DBD5`, a contrast of about 1.15 to 1.
  WCAG 2.2 asks for 3 to 1 for the parts that identify a control
  (https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html).
- Proposal: derive rail and off-switch outline from the theme with a least contrast. Open task 265
  covers only pressed and focused buttons.
- Size: medium. Could break: the look of every theme, so compare several before and after.

Origin: entry 4 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
