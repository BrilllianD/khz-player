# Minor: seams of library, config and downloads

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. Library view enums are defined in `config`. AB34 of the previous review still shows: `LibraryView` and `TrackSort`, with domain rules such as `uses_plays` and `is_ranked`, live in `config`, while `Repeat` lives in `playlist`. A change of a library view needs an edit in two modules, which costs locality.
   - Where: src/config.rs:63, src/config.rs:133, src/library/views.rs:8
   - Done when: both enums are defined in the library module and `config` only imports them.

2. General file helpers and a dependency cycle in `config`. the atomic write and the "set aside" helpers now serve covers, M3U export and EQ presets too, but they are part of the settings module. `config` also takes `MAX_DB` from `eq_presets`, which takes six names from `config`, so neither can be read alone.
   - Where: src/config.rs:537, src/config.rs:728, src/config.rs:856, src/eq_presets.rs:5, src/library/art.rs:105, src/m3u.rs:140
   - Done when: the file helpers are in a module of their own and `eq_presets` and `config` no longer import each other.

3. The scan's mark and delete protocol is the public interface of `db`. the scanner must call `clear_seen`, `mark_seen_under`, `mark_unseen`, then `mark_seen` or an upsert per file, then `delete_unseen`, in this order. `delete_unseen` takes no scope, so a call at the wrong moment deletes rows that an interrupted scan left unmarked. Only the scanner uses these functions, so the `db` interface is wider than its other callers need and gives them no leverage.
   - Where: src/library/db.rs:385, src/library/db.rs:449, src/library/db.rs:486, src/library/scanner.rs:264, src/library/scanner.rs:291
   - Done when: outside `db`, a scan is begun, fed and finished through one value, and `delete_unseen` is not callable alone.

4. Adding a folder follows a link that a scan refuses. AB35 still shows, and the walks have moved further apart. The scan of a folder skips a link to a folder above it; the adder does not, so adding `Music/A` that contains a link to `Music` adds the whole library to the playlist.
   - Where: src/library/adder.rs:65, src/library/scanner.rs:145, src/library/scanner.rs:520, src/library_watch.rs:418
   - Done when: a test adds such a folder and gets only its own files, through the walk the scanner uses.

5. `track_for` belongs to the library, not to the add job. AB38 still shows. "The library row, else read the file" is used by transport and events as well, but it is part of one job's module.
   - Where: src/library/adder.rs:35, src/app/playlists.rs:156
   - Done when: `track_for` is a function of `library` or `db` and the adder imports it.

6. The M3U reader takes its text decoder from the tag reader. AB37 still shows: the playlist format depends on the tag module only for the CP1251 table.
   - Where: src/m3u.rs:116, src/library/tags.rs:94
   - Done when: the table is in its own module that both import.

7. Tool versions, with mpv's, are part of the download module. `probe` also answers for mpv, so `download` depends on `video` for a value that only the About and Downloads windows show. The probe types share little with a download run.
   - Where: src/download.rs:189, src/download.rs:198
   - Done when: the version probe is a module of its own and `download` does not name `crate::video`.

8. Failure causes known by type are turned into text and matched back. matching text is needed for yt-dlp's own errors, but "not found", "no progress" and "stopped unexpectedly" are the player's own causes, one of them written in `app/downloads.rs`. A reworded text can fall through to "something went wrong, see Details"; the tests repeat the literals and do not tie all of them to their source.
   - Where: src/download.rs:550, src/download.rs:620, src/download.rs:626, src/app/downloads.rs:245
   - Done when: the player's own causes reach `plain_cause` as a variant, and `PLAIN_CAUSES` holds only yt-dlp's texts.

9. Both `db` and the app clear `Playlist::dirty`. `save_playlist` changes the playlist it stores, and its caller clears the same flag again, so it is unclear who owns the saved state.
   - Where: src/library/db.rs:556, src/app/persist.rs:293
   - Done when: one of the two clears the flag.

10. What a file format can do is spread over four lists. the extensions that are scanned, read as Matroska, read as Ogg and written are separate lists that already disagree: `oga` is scanned but not written, and `mka` has a Matroska branch but is not scanned. Tasks 302 and 320 are about these same two formats. A new format needs four edits with no check that they agree, which costs locality.
   - Where: src/library/tags.rs:22, src/library/tags.rs:207, src/library/tags.rs:229, src/library/tag_write.rs:636
   - Done when: one table gives container, "scanned" and "tags written" per extension, and the four places read it.

11. The ID3 writer repeats the names of the field table. `Field::names` is described as every name the reader takes, and the Vorbis writer uses it, but `edit_id3` lists the album artist and date frames again. A name added to the table alone would not be removed from an ID3 tag.
   - Where: src/library/tag_write.rs:916, src/library/tag_write.rs:926, src/library/tag_write.rs:578
   - Done when: `edit_id3` takes the names it removes from `Field::names`.

12. Relative folders in the config depend on where the player was started. `library_roots = ["Music"]` or a relative `[download] folder` is accepted without a message and then means another folder for each start folder. The settings window writes absolute paths, so only a hand-edited file shows it.
   - Where: src/app/mod.rs:1577, src/app/downloads.rs:302
   - Done when: a relative folder is either reported like other bad values or resolved by a documented rule.

13. A new numeric setting needs two hand-kept entries in `clamp`. the range and the report of a changed value are separate lists, so a forgotten `note` corrects a value without telling the user. The pinned key test does not cover this.
   - Where: src/config.rs:520, src/config.rs:568
   - Done when: the range and the report come from one entry per key, or a test checks each clamped key for its message.
