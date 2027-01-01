# Paths from outside: a relative path is stored as typed, and three rules spell a path

One function that turns outside input into a library path solves both. The relative path needs its own fix and test even if the larger change waits. Paths already stored relative stay broken, so decide whether a start repairs or reports them.

🔴 A relative path on the command line is stored as it was typed. with no player running, `cd ~/Music && khz-player a.mp3` passes `a.mp3` through `add_paths`, which only expands `~`, and `save_playlist` stores `a.mp3`. After a start from another folder, such as from the menu, the entry points to a file that does not exist. Meanwhile it also misses its library row, and its plays and AUTO preset are kept under `a.mp3`. With a player already running the same command works, because `forward_url` joins the current folder. A relative M3U file and the "Add path" prompt take the same way. No later step makes the path absolute: the adder, `tags::read` and `db` keep it as given.

🟡 No module owns the identity of a path. A path from outside is spelled by three rules: `under_root` rejects `..`, `m3u::normalize` resolves it, and `forward_url` keeps it. `khz-player ../b/x.mp3` sent to a running player is therefore added as `/m/a/../b/x.mp3`, which misses the row, plays, AUTO preset and loudness of `/m/b/x.mp3`. The question "is it under a music folder" has two rules, a plain `starts_with` and `under_root`, which adds the refusal of `..`. Every new entry point has to choose a rule again, which costs locality.

- Strength: Worth exploring (No module owns the identity of a path)
- Where: src/app/mod.rs:685, src/app/playlists.rs:162, src/app/mod.rs:818, src/mpris.rs:310; src/library/scanner.rs:402, src/app/downloads.rs:311, src/library/views.rs:311, src/app/mod.rs:1530, src/m3u.rs:147, src/mpris.rs:310
- Done when:
  - a test starts the app with a relative file and with a relative M3U file, and every stored playlist path is absolute and equal to the one the forwarded launch gives.
  - one function turns outside input into a library path, every entry point calls it, and a test shows that `..` and plain spellings reach the same `tracks` row.
