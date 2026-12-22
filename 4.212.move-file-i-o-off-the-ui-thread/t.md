# Move file I/O off the UI thread

`plays_as_video` runs `tags::has_video` (open plus a symphonia probe) on the UI thread on every
prefetch refresh and the result is not cached on `Track` (RY4). After a download, `tags::read`
and a full `db::load_tracks` run on the UI thread (RB, downloads), and `remove_dead` stats every
row there (RB).

- Where: `src/app/transport.rs:217-224`, `src/library/tags.rs:299`,
  `src/app/downloads.rs:448,476`, `src/playlist.rs:258`
- Done when: `has_video` is computed once per track off the UI thread and cached; download
  arrival and remove-dead do their file work on a job.
