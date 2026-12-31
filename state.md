## In progress (session of 2026-12-31, evening)
Release 0.9.1 (epic 318). Approved by the user: the roadmap /home/bronnikov/.claude/plans/khz-roadmap-0.9.1-to-0.11.0.md and the order of work ~/.claude/plans/glittery-waddling-heron-of-b3b9a7a7-9a80-4a75-86b8-0ee71475de8c.md: up to the release of 0.9.1 by the agent (push, tag v0.9.1, GitHub release, package in ~/pkgs), then a stop before the hand checks. Pipeline: `orchestrate` skill, second review by codex on each slice.
Plans in ~/.claude/plans/khz-0.9.1/ (P below). C6 is relaxed by the user (ruling at the end of P/outline-constraints.md), so slice 5 stays in 0.9.1.
- Slices 1 (314, 311), 2 (316, 317, 295), 3 (307) and 4 (308, 309, 297): done, pushed, reviewed twice, no fix wave. CI is green again (823cc06). Rulings in P/slice-N-findings.md.
- Slice 5 (303, 306): done, pushed up to 9d8f4b8, two reviews, one fix wave, one more fix by the main agent; approved. Rulings in P/slice-5-findings.md. The agent, not the user, set a longer lead for Opus (0.4 s) and MP3 below 32 kHz (2.5 s); say so in the final report.
- Manual test of the release build 4de18d9: brief P/manual/brief.md, report P/manual/report.md (running 2026-12-31).

## Next steps
5. Fix the defects of the manual test, then release 0.9.1: every command of .github/workflows/ci.yml locally, plugin tests, scripts/package-guard-test.sh; one manual test of the release build in the box by a general-purpose agent; `release` skill (version also in contrib/omarchy-plugin/manifest.json); hand-check list of at most 10 items in /mem/projects/khz-player/runs/khz-0.9.1-hand-checks.md with a task; update the walkthrough below; close 318. Then stop and report.
6. When the user says "начинаем ручные проверки": 34 open hand checks (267, 287, 292, 298, 301, 305) by /mem/projects/khz-player/runs/khz-0.9.0-hand-checks-walkthrough.md, updated for 0.9.1 first. Two of them (0.8.0: 3 and 8) need days. Skip what is marked.
7. Design session of 218 with the user, from /mem/projects/khz-player/notes/ab-loop-spike.md. Then 0.9.2 (epic 319).

Box tool for headless checks: ~/.claude/plans/khz-0.7.3/uibox/box.sh. The stand /tmp/khz-ui/hc is lost at a reboot.
The `manual-tester` role takes only web stacks; for the player give the brief to a general-purpose agent.
Asked by the harness in this session: run independent slow gates side by side; still run all of them.

Limits and defaults of the four releases, for the user:
- the defaults in the ruling sections of the slice plans and in the open questions of both outlines; 0.7.2 slices 1 to 4 had no second review; 293; the "Not checked" list of ~/.claude/plans/khz-0.7.2/manual-test-report.md; the installed player is khz-player 0.9.0.r7.g4405ace (2026-12-31);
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
- 0.9.1 slice 1, for the final report: README does not say that `Ü` and `Å` at the place of `[` act as `[` (codex S3); the tests keep two copies of `objectBlock` (F1, accepted); S1 and S2 disproved. Not checked live: a button of a player without shuffle or repeat, layouts de and fr;
- 0.9.1 slice 3: with 5 files on a dead mount unanswered, a pick can still start after almost 10 s, as before (decided on 307);
- 0.9.1 slice 4 defaults: a resize by the user in the first 2 s after a start is not saved; an empty path from the folder dialog gives only a log line; clearing one track asks `Remove 1 track from "Rock"?`.
- 0.9.1 slice 5: a WebM or MKV deleted while it plays can no longer seek; other codecs than Opus in MKV are not exact (FLAC, PCM up to 21 frames, MP3 26 ms); AAC with PNS noise differs in the noise bands; an MKV with video reads about 34 s before the target, not measured with video; an MKV whose picture outlasts its sound can be sought past the sound;
- 0.9.1 codex findings not taken: slice 5 run 1 S1, S3, run 2 S1 to S9; slice 2 F2 and S3, slice 3 S1, slice 4 S1 (see the findings files).

## Blocked / open questions
Waiting for the user, not blocking: the hand checks; magnifier 230; video sound 239; whether YouTube downloads still stall since the proxy fix (189); 304 and 296 (defaults: leave as is); about 20 tracks with known tempo for 252; deleting the merged local branch `262-lent`; `yman init` for the merge driver path that `yman status` warns about.
