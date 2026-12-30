## 2026-12-30T06:26:40Z — Bronnikov Aleksandr

phase: -
decision: A waiting tag write goes before queued scans and upserts; the gate counts waiting runs, not only the active one
why: a watcher that reports all the time could otherwise keep a save waiting without end
evidence: inferred: end_scan starts the queued scan at once
result: open

## 2026-12-30T06:26:40Z — Bronnikov Aleksandr

phase: -
decision: In edit mode File info has only Save and Cancel; Esc and Cancel go back to the read-only view and drop typed text, a click beside the window does nothing
why: the dialog cannot close over a running write, and a stray click loses no text
evidence: inferred: egui should_close is true for Esc and for a backdrop click
result: open

