# Matroska rows show the file name instead of the title tag

Split from yman 236 (hand-check walkthrough 222, items A8 and B1).

Steps: add an `.mkv` with a title (ffmpeg and yt-dlp write it to the segment title).
Expected: the row, the track display and MPRIS show the title.
Actual: they show the file name; the mpv window shows the title.

Cause (read in the code): lofty does not parse Matroska, and symphonia-format-mkv 0.6.1 parses the segment title but keeps it private (`segment.rs:971`). Options: a small EBML reader for `Info/Title`, or the mpv property `media-title`, which works only during playback.

- Done when: an `.mkv` with a title shows it in the row and in MPRIS.
