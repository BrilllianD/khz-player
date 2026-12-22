# Playlist: duplicate rows on sort and non-audio files in the adder

`reorder_by_path` picks the first row with the path, so Sort and Randomize move current and the
cursor to the first copy of a duplicated track (RY16). The adder accepts any existing file as a
track, with no `is_audio` filter, so a dropped folder adds images and text files (RY17).

- Where: `src/playlist.rs:322-323`, `src/library/adder.rs:142`
- Done when: a playlist with two copies of a track keeps current on the playing copy after a
  sort; dropping a folder with `cover.jpg` and `notes.txt` adds neither.
