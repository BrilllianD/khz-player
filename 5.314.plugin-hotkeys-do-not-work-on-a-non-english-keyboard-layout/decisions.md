## 2026-12-31T00:22:05Z — Bronnikov Aleksandr

phase: -
decision: AltGr with a letter acts like the key at its place on a US keyboard
why: Qt sets no modifier flag for AltGr, so the panel cannot tell it apart; smallest reversible default
evidence: measured: headless Quickshell 0.3.2, AltGr+Z gives key 0xbb (de) and 0x141 (fr) with no modifier flag
result: open

