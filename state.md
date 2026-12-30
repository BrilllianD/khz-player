## In progress
Nothing. The plan below is finished; everything is pushed, no agent runs.
Plan approved by the user 2026-12-29, run without the user: /home/bronnikov/.claude/plans/4d-groovy-hanrahan-of-d8bb929f-9a5c-45b2-bd2e-28bae239c2c9.md (0.7.2, 0.7.3, 0.8.0, 0.9.0, then a loop spike for 218; the agent releases each version itself). Pipeline: `orchestrate` skill, second review by codex on each slice.
- 0.7.2 is released: tag v0.7.2 (5148e0f), GitHub release, Arch package in ~/pkgs.
- 0.7.3 is released: tag v0.7.3 (d9be3d1), GitHub release, Arch package in ~/pkgs, epic 290 closed. Plans and reports: ~/.claude/plans/khz-0.7.3/ (box tools for a manual test: uibox/ there).
- 0.8.0 is released: tag v0.8.0 (3d8f1d1), GitHub release, Arch package in ~/pkgs, epic 247 closed. Plans, rulings and reports: ~/.claude/plans/khz-0.8.0/ (slice-1.md to slice-6.md, manual-test-report.md). The audio baseline tests are load-sensitive (299).
- 0.9.0 is released: tag v0.9.0 (d3a3f77), GitHub release, Arch package in ~/pkgs, epic 248 closed. Plans, rulings and reports: ~/.claude/plans/khz-0.9.0/ (slice-1.md to slice-5.md, manual-test-report.md). A build of main upgrades library.db for good: own XDG_DATA_HOME.
- Loop spike for 218 done: /mem/projects/khz-player/notes/ab-loop-spike.md, throwaway branch prototype/218-loop (pushed).

## Next steps
0. When the user says "начинаем ручные проверки": walk them through the hand checks of 0.7.0 to 0.9.0 (267, 287, 292, 298, 301, 305) by the approved plan /mem/projects/khz-player/runs/khz-0.9.0-hand-checks-walkthrough.md. The agent did its part on 2026-12-30 in a headless box: 36 of 70 marked in the lists (34 passed, 2 failed). The other 34 are for the user, 2 of them (0.8.0: 3 and 8) need days; do not start without their word, and skip what is marked.
1. With the user: design session of 218 (0.10.0), start from the spike note. Bugs from the hand checks go first.
2. Bugs from the hand checks: 307 (slow local pick after a hung file), 308 (tiled start replaces the floating size), 309. Open small tasks: 303, 306 (seek in M4A, MP3, Opus), 302, 304 (user decides), 294 to 297, 299.
Test stand for 307 and 308: /tmp/khz-ui/hc (h.sh, box-tiled.sh, test media, sshfs sources; lost at a reboot), box tool ~/.claude/plans/khz-0.7.3/uibox/box.sh; sshfs is installed, all boxes are down, both mounts are off.
The `manual-tester` role takes only web stacks; for the player give the brief to a general-purpose agent.

Limits and defaults of the four releases, for the user:
- the defaults in the ruling sections of the slice plans and in the open questions of both outlines; 0.7.2 slices 1 to 4 had no second review; 293; the "Not checked" list of ~/.claude/plans/khz-0.7.2/manual-test-report.md; the installed player is khz-player-git 0.5.0, not the ~/pkgs package;
- 291, fixed in 0.8.0; until it is installed do not scan or add folders while a drive inside a music folder is disconnected;
- 262: a dead mount was tried on 2026-12-30 only as a stopped sshfs on the same PC (passed; the process ends only when the mount answers, a kernel limit), not on a real network; while paused, or while no audio output opens, the report about a stuck gapless successor waits; a hung reopen after the join is heard keeps the old title and clock up to 10 s; a revoke during a late first read of the successor in a Tempo chain changes the last 88 to 106 ms of the predecessor; one 21.4 ms gap in a control run did not recur in 10 repeats, cause unknown;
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
- 0.9.0 slice 3: raw captures of Icecast streams in Ogg may be refused for tag editing; other limits and defaults in the rulings of slice-3.md to slice-5.md; no undo for tag edits; ID3v1, APE and RIFF INFO keep old values (304);
- the GitHub CI workflow is switched off by hand, its last runs failed on formatting; its commands run locally before each release.

## Blocked / open questions
Waiting for the user, not blocking: the 34 unmarked hand checks of 0.9.0 (305), 0.8.0 (301), 298 (0.7.3), 292 (0.7.2), 287 (0.7.1), 267 (0.7.0); magnifier 230; video sound 239; 189 needs a stalling link; design session of 218 (0.10.0); deleting the merged local branch `262-lent`; `yman init` for the merge driver path that `yman status` warns about.
