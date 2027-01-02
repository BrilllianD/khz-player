## 2027-01-02T20:24:53Z — Bronnikov Aleksandr

phase: 0.9.3 slice 2 design
decision: A download address or added path that is refused still closes its prompt; only import and export keep it
why: 363 names import and export, and src/app/downloads.rs is outside the slice
evidence: measured: a refused address closed the prompt in the headless box
result: open

