## 2026-12-31T03:32:57Z — Bronnikov Aleksandr

phase: -
decision: A seek in an M4A that was read to its end opens the file anew by its path
why: symphonia-format-isomp4 0.6.1 cannot start its atom iterator again; the engine test shows that a user meets the error
evidence: measured: engine test gives 'isomp4: no atom pending read' before and passes with the trial version
result: open

