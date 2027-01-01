## 2027-01-01T18:33:20Z — Bronnikov Aleksandr

phase: -
decision: Edge scroll while dragging is 170 points per second, without animation
why: Keeps the present speed at 60 Hz; the nominal 360 would double it
evidence: inferred: a model of egui's scroll animation gives 168 points/s at 60 Hz and 273 at 144 Hz
result: open

