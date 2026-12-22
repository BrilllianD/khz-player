# Video backend parity: sleep fade and load errors

The sleep timer fade only calls `audio.set_sleep_gain`, so a video track keeps full volume and
then stops abruptly (RY3). A video `Ended` with an error keeps `now`, `now_track` and the title,
while the engine `LoadFailed` path clears them, so the title bar and MPRIS keep naming the
failed track (RY31).

- Where: `src/app/playback.rs:266-282`, `src/app/events.rs:38-46,153-166`
- Done when: the sleep fade lowers mpv volume too (or the README says it does not); a video load
  error clears `now` and syncs the title, as on the engine path.
