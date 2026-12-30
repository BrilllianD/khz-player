## In progress
Plan approved by the user 2026-12-29, run without the user: /home/bronnikov/.claude/plans/4d-groovy-hanrahan-of-d8bb929f-9a5c-45b2-bd2e-28bae239c2c9.md (0.7.2, 0.7.3, 0.8.0, 0.9.0, then a loop spike for 218; the agent releases each version itself). Pipeline: `orchestrate` skill, second review by codex on each slice.
- 0.7.2 is released: tag v0.7.2 (5148e0f), GitHub release, Arch package in ~/pkgs.
- 0.7.3 is released: tag v0.7.3 (d9be3d1), GitHub release, Arch package in ~/pkgs, epic 290 closed. Plans and reports: ~/.claude/plans/khz-0.7.3/ (box tools for a manual test: uibox/ there).
- 0.8.0 is released: tag v0.8.0 (3d8f1d1), GitHub release, Arch package in ~/pkgs, epic 247 closed. Plans, rulings and reports: ~/.claude/plans/khz-0.8.0/ (slice-1.md to slice-6.md, manual-test-report.md). The audio baseline tests are load-sensitive (299).
- 0.9.0 (epic 248, tasks 251, 258, 259, 260, 300, 261), folder ~/.claude/plans/khz-0.9.0/: request.md, outline.md (5 slices, accepted, rulings at its end), outline-constraints.md. Slice 1 (stored loudness, schema v9): tasks 1 and 2 done and pushed (3d8f1d1..e4cb5ad); closed: Approved, F1 (minor) goes into slice 2 task 3. Slice 3 (safe tag writing): plan slice-3.md accepted, waits for slice 2. Slice 2 (measuring): tasks 1 to 4 done and pushed (e4cb5ad..7707615, key check green); both reviews in (slice-2-findings.md, slice-2-second-review-1.md, rulings in slice-2.md); closed at 0058cf5 (rulings at the end of slice-2.md), 251 and 258 done. Slice 3 (259, slice-3.md, base 0058cf5): task 1 done and pushed (f618a07); task 2 done and pushed (e0e6279); task 3 (key check) done and pushed (010154b); both reviews in (slice-3-findings.md, slice-3-second-review-1.md, rulings in slice-3.md); fix wave done, gated and pushed (141d58a, slice-3-fix-report.md); re-review approved, codex run 2 ruled, slice 3 closed at 141d58a, 259 done; 260 claimed, slice 4 plan accepted (slice-4.md, 3 tasks, base 141d58a); task 1 done and pushed (19c9fb5); task 2 (Edit in File info) done and pushed (5981d00); task 3 (key check, pictures) done and pushed (00a6809); both reviews in (slice-4-findings.md, slice-4-second-review-1.md, rulings in slice-4.md); fix wave done and pushed (3489301, slice-4-fix-report.md); slice 4 closed, 260 done. Slice 5: map slice-5-map.md, carried items slice-5-carry.md (F2 first), plan slice-5.md accepted (4 tasks, rulings at its end), base 3489301; task 1 (order in ID3v2.3 with a 2.4 frame) done and pushed (b634b3a); task 2 (selection survives a reload) done and pushed (a31a359), 300 is closed with the slice; task 3 (window for several files, 261) at work (slice-5-task-3-report.md). The M4A seek bug found by the tests is task 303, not for 0.9.0. A build of main upgrades library.db for good: own XDG_DATA_HOME.

## Next steps
1. 0.9.0: slice by slice per `orchestrate`, then the release steps of the plan.
   The `manual-tester` role takes only web stacks; for the player give the brief to a general-purpose agent (sonnet), as for 0.7.3.
2. Loop spike for 218, then stop and report.

Final report to the user names:
- the defaults in the ruling sections of the slice plans and in the open questions of both outlines; 0.7.2 slices 1 to 4 had no second review; 293; the "Not checked" list of ~/.claude/plans/khz-0.7.2/manual-test-report.md; the installed player is khz-player-git 0.5.0, not the ~/pkgs package;
- 291, fixed in 0.8.0; until it is installed do not scan or add folders while a drive inside a music folder is disconnected;
- 262: a real network mount was not tried; while paused, or while no audio output opens, the report about a stuck gapless successor waits; a hung reopen after the join is heard keeps the old title and clock up to 10 s; a revoke during a late first read of the successor in a Tempo chain changes the last 88 to 106 ms of the predecessor; one 21.4 ms gap in a control run did not recur in 10 repeats, cause unknown;
- 286, 263: a window closed under 820 points with the library on opens at its last width of 820 or more; the first start after the update may be too wide once; a drag that ends inside the 2 s wait saves only the library's width;
- 289: the row stands at the top of the list and is not marked; on a repeated opening one frame can show the old place;
- 0.7.3 manual test: no critical finding; 295, 296, 297 filed, all old; its report lists what was not checked (sound by ear, keyboard seek and pause under a stall, stall below 1x speed, playlist rename, M3U, shuffle, repeat, video, double size); 269: the lost moves are not the player's fault, 294 open;
- a failed quiet scan of paths is not retried;
- 0.8.0: a track restarted with Previous or Play counts as one play, as these are seeks;
- 0.8.0: a drive mounted inside a listed folder loses its rows at a full scan while it is away, and with watching on each start makes one (way out: list the drive as its own folder);
- 0.8.0 has no automatic backup before the database upgrade (README says how to copy); codex minors of slice 1 not taken: S1, S2 (run 1), S1 to S3 (run 2);
- codex findings of 0.8.0 slice 2 not taken: S1 to S5 (run 1), S1 to S4 (run 2; S2: nested folders with an odd spelling in a hand-edited config can list a file twice until the next full scan);
- 0.8.0 slice 6, limits: see the rulings in slice-6.md; a folder moved away or deleted and at once made again empty keeps its tracks until a full scan;
- 0.8.0: the "Not checked" list of its manual-test-report.md; backup of the user's library and config in ~/khz-backup-2026-12-30;
- 0.8.0 slice 3, not taken or accepted as limits: see the three ruling sections at the end of slice-3.md;
- codex minors of 0.7.3 not taken: slice 2 S7 (run 1), S8 (run 2); slice 3 S3, S5 (run 1), S4 to S6 (run 2); slice 4 S1 (run 1), S1 to S3 (run 2); slice 5 S2 (run 1); slice 6 S1 to S4, S6 (run 1);
- 0.9.0 slice 3: raw captures of Icecast streams in Ogg may be refused for tag editing; other limits in the rulings of slice-3.md; slice 4 defaults: rulings of slice-4.md.

## Blocked / open questions
Waiting for the user, not blocking: hand checks of 0.8.0 (301), 298 (0.7.3), 292 (0.7.2), 287 (0.7.1), 267 (0.7.0); magnifier 230; video sound 239; 189 needs a stalling link; design session of 218 (0.10.0); deleting the merged local branch `262-lent`; `yman init` for the merge driver path that `yman status` warns about.
