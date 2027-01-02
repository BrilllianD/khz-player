# A drive mounted inside a library folder loses its rows in a full scan while it is away

Found by the designer of slice 12 of 0.9.2 (run on 10cf1d4) and left as it is there.

- A drive is mounted at a folder inside a library root (`music/drive`), and the root has other music. A full scan while the drive is away finds the mount folder missing or empty and deletes the rows of the drive.
- The rows come back with the next scan that sees the drive. Plays, EQ choice and loudness are kept by path in other tables; the date added (`added_at`) is set anew.
- The watcher keeps such rows: it drops what lies at, under or above a mount point that went away. The scan does not know the mounts.

Beside it, by reading only: a full scan follows a link inside a root to a folder above the root (`z:` to `/` of a Wine folder). Not following it would delete the rows it brought, so that needs a decision too.

Done when: a full scan keeps the rows under a mount point that is away, or the design names the limit; the date added survives.
