## 2026-12-17T01:40:16Z — Bronnikov Aleksandr

phase: -
decision: Fixed modal: the right column is a ScrollArea of fixed size (remaining width x 13 rows of interact_size.y + item_spacing.y), per-section scroll id; each section is an egui::Grid (label column min width 140, control column), boolean settings become label + bare checkbox, hints sit in the control column under their control
why: the Library section grows with the folder count, so no largest-section size exists; a scroll area keeps one size for any content. A bare checkbox keeps the label column the only place for names
evidence: inferred: src/ui/settings.rs library() lists one row per library root
result: open

## 2026-12-17T01:45:34Z — Bronnikov Aleksandr

phase: -
decision: Preamp/Untagged sliders use add_enabled per row, not add_enabled_ui around both rows
why: a child Ui from add_enabled_ui loses the Grid layout, so end_row would not reach the grid
evidence: inferred: egui Grid state lives in the parent ui placer
result: open

## 2026-12-17T01:45:34Z — Bronnikov Aleksandr

phase: -
decision: Label checkboxes use empty text; clicking the label no longer toggles
why: grid label column holds the label
evidence: inferred: plan Risks
result: open

## 2026-12-17T01:52:59Z — Bronnikov Aleksandr

phase: -
decision: Keep ScrollArea::both() in the settings modal body
why: The 900 px Audio stub pushed the modal off SCREEN; wide content now scrolls sideways instead of being clipped
evidence: measured: modal_is_one_size_for_every_section goes off screen with vertical()
result: open

