# Settings: harden hover tests, stop Visualization row hover shift

Follow-up of yman 165 review (re-review F3, second review S2/S3).
1. Hover tests in src/ui/settings.rs aim with hardcoded geometry (21 px pitch, close.left()+5, WIDEST=3, 2*5+4). Read padding/spacing from ctx.global_style(), compute WIDEST from SECTIONS, assert the pointer lies inside the hovered label's response rect.
2. Gap test checks only the right column x; also check the painted divider x and its gap.
3. Visualization row selectable_values (settings.rs:366-368) inside ui.horizontal get 2 px wider on hover (frame added), shifting siblings: same cause as U1.
Ruled out: second review S1 (left column reserves framed width, ~2 px wider at rest than before) is the intended trade-off for a still layout.
