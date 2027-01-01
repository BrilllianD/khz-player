## 2027-01-01T21:20:15Z — claude

Slice 4 of 0.9.2

## 2027-01-01T21:35:03Z — claude

4dbe7c7: yt-dlp finishes files inside the job folder, the player moves them into the download folder by rename, or by copy plus rename on another file system. A stop leaves the whole new file, the old file, or nothing. An older file is replaced only when both carry the same source address. Still open: a retry must not add a second playlist row.

## 2027-01-01T21:39:33Z — claude

d17b8a4: a retry adds a delivered file to the playlist once; the library still gets it again. Both parts are done; the slice review is next, then this closes.

## 2027-01-01T22:20:20Z — claude

Done in 4dbe7c7, d17b8a4, 1e84a72, 6b36ade, 91853cd. Reviewed. A stop leaves the whole new file, the old file, or nothing; a retry adds no second row. Limits: Retry downloads everything again; a file that cannot be moved stays in the cache as kept-*.

