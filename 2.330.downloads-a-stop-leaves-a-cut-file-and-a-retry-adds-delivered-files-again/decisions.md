## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: yt-dlp gets home: inside the job's own cache folder; the player itself moves a finished file to the download folder, by rename or, on another disk, by a copy in a folder the job creates there plus a rename.
why: yt-dlp deletes the older file before its own move, and reworks an existing file of the same name in place, so no stop handling in the player can protect the download folder while yt-dlp writes there.
evidence: measured: yt-dlp 2026.12.12, SIGTERM in the move from /dev/shm to /tmp left 404 MB of 1382 MB under the final name and the older file was gone; a second link with the same name rewrote the tags of the older song
result: open

