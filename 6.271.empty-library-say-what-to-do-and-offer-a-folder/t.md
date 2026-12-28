# Empty library: say what to do and offer a folder

From the interface review:

- Problem: a new user opens the library and sees a blank panel. Rescan answers with an error toast,
  "No library folders configured (library_roots in config.toml)". It sends the user to a file,
  although Settings, Library has "Add folder…". A search without hits is blank in the same way.
- Evidence: `f-empty.png`, `h-nomatch.png`; `src/app/playlists.rs:655`; `library_panel.rs::show`
  paints no text for an empty tree.
- Proposal: a hint in the empty tree with the button "Add music folder…" that opens Settings,
  Library. For a search: "Nothing matches" and "Clear search".
- Size: small. Could break: the keyboard focus of the tree when it has no rows.

Origin: entry 1 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
