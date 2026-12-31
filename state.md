## Stopped 2026-12-31
Release 0.9.1 (epic 318) stopped by /pipe-stop-here in slice 2 of 5, after its task 1. All agents have finished; nothing runs.

## In progress
Roadmap approved by the user on 2026-12-31: /home/bronnikov/.claude/plans/khz-roadmap-0.9.1-to-0.11.0.md. The user's "да" covers 0.9.1 up to its release by the agent (push, tag v0.9.1, GitHub release, package in ~/pkgs), then a stop before the hand checks. Pipeline: `orchestrate` skill, second review by codex on each slice.
Plans, all in ~/.claude/plans/khz-0.9.1/ (P below): outline.md, outline-constraints.md (C0 to C6), slice-1.md to slice-4.md, maps of all slices; slice 5 has no plan, see below.
- Slice 1 (314, 311): done, pushed (6dd8268, 6d8532d, 2a5a7ca), reviewed, no fix wave; rulings in P/slice-1-findings.md.
- Slice 2 (316, 317, 295; BASE_SHA 2a5a7ca): task 1 of 4 committed, 316 claimed.
- Slices 3 (307) and 4 (308, 309, 297): planned, not started.

## Unchecked results
- d4a2cfd (316), local only, not gated and not pushed. Report P/slice-2-task-1-report.md, `Status: DONE`.
- P/slice-4.md, `DESIGNED`, not read by the main agent. 308 reproduced in headless sway 3 of 3; not in the user's Hyprland (5 starts). Its live check is done: no task opens a window in the user's session. Task 4 step 2 and tasks 2 and 3 were not tried by the designer.
- Slice 5 (303, 306), designer: `BLOCKED`, no plan written. Report P/slice-5-blocked.md, prototype P/slice-5-prototype/. C6 "MP3, AAC: none" is out of reach with a 0.05 s lead (small MP3 frames), and at any lead for AAC with noise substitution; the rest of C6 is reached, 303 is fixed in the prototype.
- CI, run 52872032552 on 2a5a7ca: fmt, build-22-04 and all tests pass; `cargo clippy` 1.98 fails on `needless_range_loop` at src/ui/tag_dialog.rs:326 (`for i in 0..NAMES.len()`, old code). Local clippy 1.100 accepts it. Later CI steps have not run yet.

## Next steps
1. `sh ~/.claude/scripts/check-evidence report ~/.claude/plans/khz-0.9.1/slice-2-task-1-report.md ~/.claude/plans/khz-0.9.1/slice-2.md 1`, read `git show d4a2cfd`, then `git push` and `yman comment 316`.
2. Fix the clippy error at src/ui/tag_dialog.rs:326 in its own commit (loop over `NAMES.iter().enumerate()`), push, watch CI (`gh run list`). If CI cannot be made green cheaply: `gh workflow disable CI` and a task with the reason.
3. Slice 2 tasks 2 (317), 3 (295), 4 (key check), one implementer at a time; then the reviewer and second review run 1 over 2a5a7ca..HEAD, fix wave, re-review.
4. Slice 3 from P/slice-3.md, slice 4 from P/slice-4.md (`User decides:` lines take their defaults), slice 5 last and alone.
   Before slice 5: rule on C6 (see the open question), write the ruling into outline-constraints.md, then dispatch a designer with P/slice-5-map.md, P/slice-5-blocked.md and the prototype. If a task grows past its weight, the WebM part may become a task of its own.
5. Release 0.9.1: every command of .github/workflows/ci.yml locally, plugin tests, scripts/package-guard-test.sh; one manual test of the release build in the box by a general-purpose agent; `release` skill (version also in contrib/omarchy-plugin/manifest.json); hand-check list of at most 10 items in /mem/projects/khz-player/runs/khz-0.9.1-hand-checks.md with a task; update the walkthrough below; close 318. Then stop and report.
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

## Blocked / open questions
C6 for slice 5, recommended by the agent, not yet decided: (a) lead 0.2 s for MP3 and AAC (every measured MP3 then exact, seek times stay within 10 ms at the median); (b) AAC exact except the noise bands of PNS. The other way, as approved in the roadmap: slice 5 leaves 0.9.1.

Waiting for the user, not blocking: the hand checks; magnifier 230; video sound 239; whether YouTube downloads still stall since the proxy fix (189); 304 and 296 (defaults: leave as is); about 20 tracks with known tempo for 252; deleting the merged local branch `262-lent`; `yman init` for the merge driver path that `yman status` warns about.
