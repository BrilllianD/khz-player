## 2026-12-26T02:21:15Z — Bronnikov Aleksandr

phase: -
decision: Fix the hover size in one helper (widgets::steady_selectable), not in the theme visuals; clippy disallowed-methods bans the raw egui calls
why: A zero resting stroke in the theme would also strip the border of plain buttons, text fields, checkboxes and closed combo boxes; an unselected selectable paints no frame at rest, so the helper changes no paint
evidence: inferred: read egui 0.36.2 widget_style.rs button_style, button.rs atom_ui, combo_box.rs, text_edit/builder.rs and src/theme.rs
result: open

