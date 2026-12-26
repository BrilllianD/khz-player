## 2026-12-20T11:30:31Z — Bronnikov Aleksandr

Release checklist item (slice 4 review F3): the 0.5.0 release commit must add <release version="0.5.0" date="..."/> to khz-player.metainfo.xml, matching the CHANGELOG heading; scripts/package-guard-test.sh fails CI with 'FAIL: metainfo lacks release' otherwise.

## 2026-12-20T13:15:48Z — Bronnikov Aleksandr

Release walkthrough must also cover slice 14 Task 2 Step 3 hand check (skipped: desktop locked): the download activity indicator in the main window title strip shows during a download, its click opens the Jobs dialog, and dragging the title strip still moves the window.

## 2026-12-20T13:29:34Z — Bronnikov Aleksandr

Release walkthrough must also cover slice 15 Task 1 Step 11 hand check (skipped: no display in the implementer session): Ctrl+F with the library hidden shows it with the caret in search, and typing f, z, Space goes into the field; Ctrl+PgDn on the last playlist tab goes to the first; Tab repeatedly reaches an EQ band slider, Up raises it, Space does not pause, Esc then Space pauses; in the jump dialog PgDn and Ctrl+End move the highlight and Home still moves the caret.

## 2026-12-20T14:10:13Z — Bronnikov Aleksandr

0.5.0 walkthrough also needs the slice 16 hand checks (no display during the run): pick each of the five library views in the header switch and see tracks in each; pick Folders, restart, the panel restores Folders; in Tracks click Duration twice, the order reverses and the arrow marks the column; Ctrl+F, type a query, switch views, the query survives.

## 2026-12-20T14:24:11Z — Bronnikov Aleksandr

0.5.0 walkthrough also needs the slice 17a hand checks: Ctrl+click two albums and a track, right click one, 'Add selection to playlist' appends in tree order; double click a selected row appends the selection; double click a lone track plays it; Shift+click across an open artist selects the visible lines between; 'Enqueue selection' while another playlist plays shows the toast and adds nothing; both Track list and Folder tree views; selection colour and cursor stroke look right.

## 2026-12-20T14:46:27Z — Bronnikov Aleksandr

0.5.0 walkthrough also needs the slice 17b hand checks: click the library tree, its border turns accent; Down, Down, Shift+Down, Enter appends three rows' tracks in tree order and nothing plays; End scrolls to the last line; Delete and Ctrl+Down leave the playlist as is; Up does not change the volume; Space pauses; click the playlist, Up moves the playlist cursor again; Ctrl+F, type, Esc, Down moves the tree cursor.

## 2026-12-26T01:44:32Z — Bronnikov Aleksandr

0.5.0 and 0.6.0 are released; the next plan is ~/.claude/plans/khz-0.7/outline.md. Closed on the user's OK.

