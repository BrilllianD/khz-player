# Downloads land in the list that was active when requested

`download_file` adds the file to `self.playlists[self.active]` when it arrives, minutes after the
request, while every other add path captures the target at request time; switching tabs during
a download sends the file to the wrong list (AY6). The README promises for download-to-library
and download-to-playlist (deferral during a scan, one notice per job) have no test (RY12).

- Where: `src/app/downloads.rs:444-476`, `src/app/playlists.rs:67`
- Done when: the request records its target list, and an `App`-level test shows a tab switch
  mid-download does not move the file, plus the scan deferral and the single notice.
