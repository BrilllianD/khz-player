# Pressed and focused buttons are weak in light themes

In rose-pine the text of a pressed or keyboard-focused button has a contrast of 2.49 on the accent fill (`active.fg_stroke` in src/theme.rs, pressed branch of `paint_button` in src/ui/widgets.rs), and the resting + tab button 2.86. Computed by the reviewer from the palette, older than the row look slice.

Done when both reach 4.5 (text) or 3 (mark) in every test palette through `Theme::readable`.
