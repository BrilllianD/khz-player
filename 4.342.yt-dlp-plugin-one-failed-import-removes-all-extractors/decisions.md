## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: One plugin file per site: khz_mailru, khz_bilibili, khz_links; the player reads yt-dlp's 'Error while importing module' line to name the broken one.
why: yt-dlp imports every plugin module on its own, so guarded imports are not needed.
evidence: measured: with a broken khz_mailru the two others load and a page with audio links still downloads
result: open

