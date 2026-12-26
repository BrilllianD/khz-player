# Keep selectable button size stable between normal and hover

Selectable buttons (tabs, dropdown items and similar) grow by 2 px on hover. Every widget state in src/theme.rs has a 1 px stroke; egui subtracts it from the inner margin and adds it back only when the frame is drawn, and a selectable button at rest has no frame. steady_selectable in src/ui/settings.rs avoids this, but only in parts of Settings.

- Done when: every selectable button and dropdown item has the same size at rest and hovered, with a test.

User wrote:
> fix paddings and margins normal and hover in buttons, dropdowns items and other controls - they dont have stable layout

Origin: written by the user; checked against the code at 49d8c25 on 2026-12-26.
Plan: ~/.claude/plans/khz-0.7/outline.md (Slice 5)
