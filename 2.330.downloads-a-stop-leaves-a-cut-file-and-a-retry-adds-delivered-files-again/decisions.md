## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: yt-dlp gets home: inside the job's own cache folder; the player itself moves a finished file to the download folder, by rename or, on another disk, by a copy in a folder the job creates there plus a rename.
why: yt-dlp deletes the older file before its own move, and reworks an existing file of the same name in place, so no stop handling in the player can protect the download folder while yt-dlp writes there.
evidence: measured: yt-dlp 2026.12.12, SIGTERM in the move from /dev/shm to /tmp left 404 MB of 1382 MB under the final name and the older file was gone; a second link with the same name rewrote the tags of the older song
result: open

## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: An existing file is replaced only when both files carry the same source URL tag; otherwise the new one is saved as 'name (2).ext'.
why: Different songs can get the same name and id (/disc1/song.mp3, /disc2/song.mp3); a name alone must not decide.
evidence: measured: yt-dlp 2026.12.12 did not download /disc2/song.mp3 beside /song.mp3 and put its URL into the older file
result: open

## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: Retry and a repeated link download the file again; no archive of delivered ids.
why: Smallest reversible choice; converted audio is downloaded again today already. A per-retry --download-archive works but overrides the user's own archive.
evidence: measured: --download-archive with 'generic <id>' lines skips delivered entries in yt-dlp 2026.12.12
result: open

