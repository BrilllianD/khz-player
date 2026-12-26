# MKV rows have no length and no title, and MPRIS gets no length while one plays

Found in the 0.6.1 hand-check walkthrough (yman 222, items A8 and B1), build 82c53bc.

Steps: add an `.mkv` that has a title tag and a duration (ffprobe: 90.021 s, "Video clip MKV"), then play it.
Expected: the playlist row shows 1:30, at the latest once mpv has reported the length; the title comes from the tag; `playerctl metadata` has `mpris:length`.
Actual: the row has no length, before and during playback. The LCD shows 1:30 during playback. The title is the file name ("clip") in the row and on the track display, while the mpv window title says "Video clip MKV". `playerctl metadata` has no `mpris:length` during playback.

Log: `khz_player::library::tags: tags /tmp/khz-media/video/clip.mkv: failed to parse file`.

Cause (read in the code, not fixed): the tag reader (lofty) does not parse Matroska, and `VideoEvent::Duration` in `src/app/events.rs:143` sets only `now.duration`, not the playlist row, and sends no metadata update to MPRIS.

- Done when: an `.mkv` row shows its length at the latest after playback has started, and MPRIS publishes the length.
