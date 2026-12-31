## 2026-12-31T02:54:55Z — claude

phase: -
decision: C6 relaxed: lead 0.2 s for MP3 and AAC, AAC exact except the noise bands of PNS; slice 5 (303, 306) stays in 0.9.1 with WebM
why: bit-exact AAC with PNS is out of reach at any lead, and 0.05 s is too short for small MP3 frames; the user chose this over leaving the slice out
evidence: measured: 0.2 s gave difference 0 on every MP3 measured, seek median under 10 ms (P/slice-5-blocked.md)
result: open

