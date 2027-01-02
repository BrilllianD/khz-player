# Minor: small defects of the 0.9.2 manual test

From the manual test of the release build, 2027-01-02. Steps and pictures: /home/bronnikov/.local/state/khz-runs/0.9.2/manual/report.md (D1, D4, D6 to D11). All but 8 are known or believed to be older than 0.9.2. Each item has its own check.

1. (D1) A first start without ~/Music shows a red scan error; an empty library folder gives "1 problem(s)" at every start. Where: src/app/events.rs.
2. (D4) Seven bad rows in a row: only the last four messages show, the reason of the picked file is lost. Where: src/ui/mod.rs (take(4)).
3. (D6) The Downloads list cuts "9.5 MiB/s - ETA 0:05" to "ETA..." at every width. Where: src/ui/jobs_dialog.rs (column of 130 points).
4. (D7) Light Omarchy theme "white": the version in the title bar has contrast 1.01, dim labels about 1.8. Where: src/theme.rs.
5. (D8, seen once) After a library folder is moved away and back, skipped rows stay grey until each is played.
6. (D9) After Stop, or after the last video of the list, an empty black video window stays over the player. Ask the user whether it is meant.
7. (D10) About 60 presses of Right 15 ms apart across a track end give a false "Audio output restored" in about half of the runs.
8. (D11, seen once, origin not checked) A FLAC that names 20 s and holds 4.4 s goes to the next track without a message.
9. After a click beside a prompt the playlist behind it shows the focus frame (part of D2; the lost keyboard itself is fixed in 0.9.2).
