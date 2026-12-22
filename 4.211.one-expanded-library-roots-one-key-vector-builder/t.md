# One expanded library_roots, one key-vector builder

`~` expansion of `library_roots` is written at five call sites (AY10). The artist and album key
vectors are built twice, verbatim (RY18).

- Strength: Strong (AY10)
- Where: `src/app/playlists.rs:415`, `src/app/downloads.rs:377`, `src/app/events.rs:533`,
  `src/app/mod.rs:396`, `src/ui/library_panel.rs:145`, `src/library/views.rs:106,161`
- Done when: one function returns the expanded roots and the five sites call it; one helper
  builds the key vector.
