## 2027-01-01T18:33:20Z — Bronnikov Aleksandr

phase: -
decision: A fast plain click after a Ctrl or Shift click is a plain click, not a double click
why: egui ignores modifiers, and a library replace cannot be undone
evidence: inferred: read egui 0.36.2 input_state and App::add_library_tracks
result: open

