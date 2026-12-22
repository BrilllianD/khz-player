# Do not save a session whose DB load failed

When `db::open` succeeds but `load_tracks` or `load_playlists` fails, `.ok()` drops the error:
the user gets an empty library or a fresh "Default" list with no toast, and the next save writes
that Default list into the DB next to the lists that failed to load (RY2).

- Where: `src/app/mod.rs:253`, `src/app/mod.rs:257`
- Done when: a test with a failing `load_playlists` shows an error toast and saves no playlist
  rows in that session.
