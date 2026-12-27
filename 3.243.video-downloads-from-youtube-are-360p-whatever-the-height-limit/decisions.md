## 2026-12-27T01:24:17Z — Bronnikov Aleksandr

phase: -
decision: The height filter stays, so a portrait video under max_height 1080 gets 608x1080 VP9, not 1080x1920
why: height in -f is the vertical size, res in -S is the smaller side; changing the filter is outside the task
evidence: measured: 09AECdjuZW0 went from 18 (360x640) to 780+140 (608x1080 VP9); with limit 1920 it is 137+140
result: open

