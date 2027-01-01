## 2027-01-01T21:20:15Z — claude

Slice 4 of 0.9.2

## 2027-01-01T21:35:03Z — claude

4dbe7c7: yt-dlp finishes files inside the job folder, the player moves them into the download folder by rename, or by copy plus rename on another file system. A stop leaves the whole new file, the old file, or nothing. An older file is replaced only when both carry the same source address. Still open: a retry must not add a second playlist row.

## 2027-01-01T21:39:33Z — claude

d17b8a4: a retry adds a delivered file to the playlist once; the library still gets it again. Both parts are done; the slice review is next, then this closes.

