## 2026-12-27T01:24:17Z — Bronnikov Aleksandr

phase: -
decision: The height filter stays, so a portrait video under max_height 1080 gets 608x1080 VP9, not 1080x1920
why: height in -f is the vertical size, res in -S is the smaller side; changing the filter is outside the task
evidence: measured: 09AECdjuZW0 went from 18 (360x640) to 780+140 (608x1080 VP9); with limit 1920 it is 137+140
result: open

## 2026-12-27T01:31:13Z — Bronnikov Aleksandr

phase: -
decision: The limit is a sort preference res:<max_height>, no height filter; it counts the smaller side
why: User wants quality and consistency: portrait gets 1080x1920; supersedes the earlier decision to keep the filter
evidence: measured: 09AECdjuZW0 137+140 at 1080; when every format is above the limit yt-dlp takes the smallest, the filter failed
result: open

## 2026-12-27T01:41:54Z — Bronnikov Aleksandr

phase: -
decision: The height limit moved from the -f filter into the sort (res:<limit>), counted on the smaller side; no hard limit and no stereo preference
why: The filter counted height only and the codec sort ranked 360p format 18 above 1080p; portrait and landscape now get the same quality (user decision 2026-12-27 per the plan)
evidence: measured: yt-dlp 2026.12.12 picks 137+140 or 299+258 at 1080p H.264 with AAC on all four test videos
result: open

