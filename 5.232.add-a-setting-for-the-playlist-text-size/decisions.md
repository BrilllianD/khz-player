## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: A text size change keeps the cursor row in view, else the current track's row, else the top row
why: Keeping only the top row pushes a cursor in the lower half out of sight when the text grows
evidence: inferred: egui keeps the scroll offset in points, so a new row height shows other rows
result: open

