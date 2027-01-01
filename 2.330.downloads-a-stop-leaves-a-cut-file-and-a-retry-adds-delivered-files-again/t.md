# Downloads: a stop leaves a cut file, and a retry adds delivered files again

Both 🟡 are about a job that ends half done. Open task 189 is about downloads that stall.

🟡 A stop during the final move leaves a cut file under its final name. Jobs are built in `~/.cache/khz-player/downloads`, and yt-dlp moves the result to the download folder. When that folder is on another file system or btrfs subvolume, the move is a copy, and yt-dlp first deletes an existing file of the same name. A cancel or a quit in the middle of the copy stops Python, and the app then removes only the job folder, so a truncated file stays in the download folder and the library takes it in. When yt-dlp downloaded again, as for converted audio, an older good copy is already gone. A retry of a video, or of audio that needs no conversion, finds the name, does not download again (`build_args`, src/download.rs:689, has no `--force-overwrites`) and works on the damaged file. It is not 🔴 because it needs both a second file system and a stop inside the move. A stall kill inside the copy is unlikely, because growth in the target folder resets its clock.

🟡 A retried playlist download adds the files it had already delivered again. yt-dlp exits with an error when one entry of a playlist fails, so the row becomes `Failed` although the other files are already in the list. Retry clears the row's file list and runs the same request; yt-dlp also prints the `after_move` line for a file it finds already downloaded (read in `YoutubeDL.py` of the installed 2026.12.12), and each such line is added to the playlist without a check. A playlist of 50 with one blocked video gives 49 duplicate rows per retry.

🔵 Finished files that are still queued at a cancel are dropped. When a playlist download is cancelled, `KHZ|F` lines that were printed but not yet read are lost. The file is on disk but is not added to the playlist. A library root still picks it up.

- Where: src/download.rs:785, src/download.rs:1002, src/download.rs:1010, src/download.rs:1029, src/download.rs:908; src/app/downloads.rs:226, src/app/downloads.rs:621; src/download.rs:1001
- Done when:
  - a test with a fake yt-dlp that prints `KHZ|S|MoveFiles|started`, writes part of `dest/<name>` and is then cancelled finds no partial file in `dest`.
  - a test sends a `File` event, then `Failed`, retries, sends the same `File` event again, and the list holds the file once.
  - the cancel path reads the queued `KHZ|F` lines before it reports the result.
