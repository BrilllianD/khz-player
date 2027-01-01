# Exit and resume: the saved position is lost

🟡 The saved position is lost when the last track cannot be opened once. At start the last track is loaded at its saved position. If that fails, for example because its disk is not mounted yet, `on_load_failed` clears `now`, and the next `save_now`, which always runs at exit, writes `last_position_ms` as empty although nothing was played. The following start, with the disk there, begins the track at 0:00.

🟡 A session end by a signal skips the whole exit path. Nothing in `src` handles SIGTERM, so at a logout, a shutdown or a plain `kill` `on_exit` does not run. The position is written only together with another config change, usually the one at track start (`src/app/events.rs:441`), so the next start resumes near 0:00 of the track and not where it was. A running yt-dlp is in its own process group (`src/download.rs:855`) and is not stopped by the player; it can go on until its next output, when it probably ends on the broken pipe (not traced to the end). Files are not damaged, as all writes are atomic.

- Where: src/app/persist.rs:43, src/app/events.rs:125, src/app/persist.rs:339; src/app/mod.rs:1445
- Done when:
  - a test starts with a saved position and a missing file, handles the failure, saves, and the config still holds the position.
  - after SIGTERM to a player that is 60 s into a track, the config holds a position near 60 s and no yt-dlp process of the player is left.
