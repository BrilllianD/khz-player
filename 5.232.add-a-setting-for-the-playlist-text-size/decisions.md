## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: A text size change keeps the cursor row in view, else the current track's row, else the top row
why: Keeping only the top row pushes a cursor in the lower half out of sight when the text grows
evidence: inferred: egui keeps the scroll offset in points, so a new row height shows other rows
result: open

## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: The number column padding scales with the font (12.0 becomes the font size)
why: The padding also holds the dot after the number; a fixed 12.0 cuts the first digit at size 24
evidence: inferred: 1000. at 24 pt needs about 72 points and would get 66
result: open

## 2026-12-27T14:59:13Z — Bronnikov Aleksandr

phase: -
decision: The playlist text slider applies live, not on release
why: Unlike the interface scale nothing moves under the pointer, and the result shows while dragging
evidence: inferred: only playlist rows read the value
result: open

