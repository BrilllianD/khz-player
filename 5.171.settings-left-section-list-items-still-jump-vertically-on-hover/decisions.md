## 2026-12-17T01:40:16Z — Bronnikov Aleksandr

phase: -
decision: Every selectable in Settings (section list and Visualization row) gets min_size = text galley + 2*button_padding + 2*max bg_stroke on both axes, at least interact_size.y high; the section list items all take the widest item's size
why: egui frames a selectable only when hovered and its framed size is 2*stroke larger; with a font taller than the default the height exceeds interact_size.y and the row grows, which the default-font tests never saw
evidence: inferred: egui-0.36.2 widget_style.rs button_style inner_margin = padding + expansion - stroke; button.rs atom_ui unframed uses the same inner margin without the stroke; theme.rs sets padding y 1, interact y 18
result: open

## 2026-12-17T01:43:32Z — Bronnikov Aleksandr

phase: -
decision: steady_size follows the plan formula (galley + 2*padding + 2*stroke on y), 2px more than the framed height
why: framed button is galley+2*padding; extra 2px is harmless, both states get the same min_size
evidence: measured: HEAD rest 21 vs hover 23 with 18px font, padding.y 1, stroke 1
result: open

## 2026-12-17T02:19:52Z — Bronnikov Aleksandr

phase: -
decision: CHANGELOG: reword the existing Settings hover bullet (Visualization choices) to cover the section list instead of adding a second bullet for 171
why: Same symptom already listed in Unreleased; outline forbids listing anything twice
evidence: measured: CHANGELOG.md:25 already holds the Visualization hover fix
result: open

