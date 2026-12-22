# Make every saved file crash-safe

`write_atomic` writes, drops and renames without `sync_all` on the file or an fsync of the
directory, so a power loss can leave a zero-length `config.toml` on XFS or ext4 with
`noauto_da_alloc`; it then loads silently as defaults, including the default `~/Music` root
(RY14). M3U export writes the target in place, so a failed write truncates the user's playlist
file (RY15). There are three ways to write a file in the tree (abs AB36).

- Where: `src/config.rs:645-668`, `src/m3u.rs:140`
- Done when: `write_via` calls `sync_all` before the rename and fsyncs the parent after it (a
  test seam counts the syncs); M3U export goes through `write_atomic`, and a failed export
  leaves the old file intact.
