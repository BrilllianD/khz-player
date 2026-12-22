# MPRIS: keep the cover and position on a metadata refresh

Every `MprisUpdate::Track` sets Position to 0 and replaces the metadata with one that has no
`mpris:artUrl`. The app resends `Track` with the same id after a tag refresh of the playing
track, and `Art` is sent only once per started track, so after a scan or tag fill desktop
widgets lose the cover for the rest of the track, and a paused track reads position 0 (RR1).
The same update is built in two places (AY8). The Can* update stops at the first failing
property while the app caches the caps as sent (RB, MPRIS Can*).

- Where: `src/mpris.rs:501,643-646,703-707`, `src/app/playlists.rs:174-181`,
  `src/app/events.rs:299-305,338-345,484`
- Done when: `Track{id:1}`, `Art(Some(p))`, then `Track{id:1}` with a new title leave
  `mpris:artUrl` for `p` and the position unchanged; one `App` helper builds the update; every
  `set_can_*` is attempted even after one fails.
