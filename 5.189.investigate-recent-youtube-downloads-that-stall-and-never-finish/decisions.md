## 2026-12-26T02:40:18Z — Bronnikov Aleksandr

phase: -
decision: Only grown bytes, a new title, stage or file, or growing files on disk restart the stall clock once yt-dlp has reported a retry; other lines restart it only before a retry
why: retry loops must end, while long healthy extraction (playlist pages) and ffmpeg work without output must survive
evidence: inferred: yt-dlp 2026.12.12 source, retry loops reprint ordinary info lines such as Destination and Downloading webpage
result: open

## 2026-12-26T02:40:18Z — Bronnikov Aleksandr

phase: -
decision: Keep the 300 s stall limit, now counted without real progress
why: yt-dlp gives up on dead media itself after 11 attempts of 20 s, about 220 s, and its own error is clearer
evidence: inferred: DEFAULT_TIMEOUT = 20 and --retries default 10 in yt-dlp 2026.12.12
result: open

