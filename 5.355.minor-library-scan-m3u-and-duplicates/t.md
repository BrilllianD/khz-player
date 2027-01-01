# Minor: library scan, M3U and duplicates

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. A library root that is itself a file loses its row at every full scan. `delete_outside_roots` keeps only the range below `root/`, not the path `root` itself, while `clear_seen` (db.rs:455) covers both. The scan stores the row of such a root and deletes it again at its end. scanner.rs:475 treats these roots as possible, but the settings dialog picks folders, so it needs a hand-edited `library_roots`.
   - Where: src/library/db.rs:429-437, called at src/library/scanner.rs:308
   - Done when: a full scan with the root `/m/a.wav` ends with one track.

2. M3U export and import do not round-trip some file names. a name with a newline is written raw and splits into two entries (RB64 of the previous review, still there). Two more cases: a relative name with a leading or trailing space is trimmed on import, and a relative name with a backslash and no slash becomes a folder path. The export adds `./` only before `#`. The imported entry then points to a missing file.
   - Where: src/m3u.rs:130, src/m3u.rs:133, src/m3u.rs:28, src/m3u.rs:78
   - Done when: write then read of ` a.mp3`, `a.mp3 `, `x\y.mp3` and `a<newline>b.mp3` gives the same paths, or the export reports the names it left out.

3. The summed playlist length can overflow on crafted `#EXTINF` values. src/library/adder.rs:131 checks the multiplication of one entry, but two missing entries with `#EXTINF:18000000000000000` give 1.8e19 ms each, and their sum is over `u64::MAX`. The playlist panel calls this while painting: a debug build panics, a release build shows a wrong total.
   - Where: src/playlist.rs:165, src/playlist.rs:173
   - Done when: a playlist with two such tracks returns a saturated total.

4. `remove_duplicate_songs` compares each row with all kept rows on the UI thread. the work is quadratic in the number of tagged rows, and the menu command runs it in the frame. A list of tens of thousands of tracks can hold the window noticeably. Line 408 also still folds case by hand instead of calling `group_key` (RB70 of the previous review).
   - Where: src/playlist.rs:409
   - Done when: candidates are looked up by (artist, title), and a test over 50,000 distinct rows does no pairwise comparison of different keys.

5. Small findings of the previous review that the code still shows. epic 193 is closed, and these are unchanged, so this is a note and not a new argument:
- RB60: a linked folder inside a root lists its tracks twice.
- RB65: the file stamp is whole seconds plus size.
- RB66: folders that differ only in invalid UTF-8 bytes share a node.
- RB62: a list that is not UTF-8 is always read as CP1251.
- RB67: every edit discards the shuffle order.
- RB42: sort lowercases both keys in every comparison.
- RB61: the compilation flag is not read.
   - Where: src/library/scanner.rs:145, src/library/tags.rs:40, src/library/views.rs:330, src/library/views.rs:382, src/m3u.rs:116, src/playlist.rs:614, src/playlist.rs:440-455
   - Done when: each is either fixed or written down as accepted in `docs/design.md`.

6. A library scan still cannot be stopped. the cancel handle is unused (`_cancel`; RB69 of the previous review, still there). After a folder is removed during the first scan of a large library, the walk and the tag reads of the old roots run to the end, and the next scan waits for them.
   - Where: src/library/scanner.rs:92
   - Done when: a test that cancels after the first batch sees the scan end before the second one, with the scan marker still set.
