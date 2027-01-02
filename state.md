## In progress
0.9.3 (epic 371): the rest of the audit minors and 362 to 369, stage A of the plan approved by the user on 2027-01-02: /home/bronnikov/.claude/plans/khz-0.9.3-plan.md. Run directory: /home/bronnikov/.local/state/khz-runs/0.9.3/. Work follows the `orchestrate` skill, slice by slice; outline.md there says what comes next. Slice 1 is done (07e17b6; rulings in slice-1-rulings.md); slice 2 is in work, slice 3 is being planned. After the tag v0.9.3: stage B, the refactors (epic 372), on main without a release.
Already in Unreleased: the video window closes after Stop and after the last video (808e06a, a347403).

Released before: 0.9.2 (epic 319), 2027-01-02, tag v0.9.2 on aeb1425; plan /home/bronnikov/.claude/plans/khz-0.9.2-plan.md, run directory /home/bronnikov/.local/state/khz-runs/0.9.2/.
Released before: 0.9.1 (epic 318), 2026-12-31, tag v0.9.1 on 0b6faf6.

## Next steps
1. When the user says "начинаем ручные проверки": the open hand checks (267, 287, 292, 298, 301, 305, 324, 370), on 0.9.2 (the user has 0.9.0.r7.g4405ace installed, so first `sudo pacman -U ~/pkgs/khz-player-0.9.2-1-x86_64.pkg.tar.zst` by the user, then "Re-read all tags" once), by /mem/projects/khz-player/runs/khz-0.9.0-hand-checks-walkthrough.md; first update it for 0.9.1 and 0.9.2. Two of them (0.8.0: 3 and 8) need days. Skip what is marked.
2. Design session of 218 with the user, from /mem/projects/khz-player/notes/ab-loop-spike.md, together with 341. Then 0.10.0 (DJ panel), 0.11.0 (246).

Waiting for the user: 230 (magnifier), 239 (video sound), 189 (stalled downloads), 304 (old tags).
Implementers run on DeepSeek again (user, 2027-01-02; the quota worked that evening). Fallback `implementer-claude` only after two BLOCKED for quota, API error or timeout.

Box tool for headless checks: ~/.claude/plans/khz-0.7.3/uibox/box.sh. The stand /tmp/khz-ui/hc is lost at a reboot.
The `manual-tester` role takes only web stacks; for the player give the brief to a general-purpose agent.
Asked by the harness in this session: run independent slow gates side by side; still run all of them.

Limits and defaults of the five releases, for the user:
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
- 0.9.1 codex findings not taken: slice 5 run 1 S1, S3, run 2 S1 to S9; slice 2 F2 and S3, slice 3 S1, slice 4 S1 (see the findings files). Of the review of the manual-test fixes: S4 (the number of failed files is not shown).
- 0.9.1 slice 5: the lead of a seek is 0.4 s for Opus and 2.5 s for MP3 below 32 kHz, set by the agent, not the user.
- 0.9.1 manual test (P = ~/.claude/plans/khz-0.9.1, P/manual/report.md), not checked: the Omarchy panel, Mail.ru and Bilibili live in the player, the GNOME proxy, Hyprland (sway was used), portal dialogs, drag from a file manager, tray, notifications, scale 2 for seeking and downloads. It ran on 4de18d9; the later fixes have tests and real downloads, no second manual test.
- 0.9.2 slices 1 to 17: findings not taken stand in the rulings at the end of the slice plans and in slice-*-rulings.md in the run directory. Manual test of 308a9cb: real downloads from YouTube, Mail.ru and Bilibili worked; not checked: the Omarchy plugin live, real sound cards and Bluetooth, a real logout, Hyprland, Measure loudness, cover window, spectrum modes, scale 0.75, hung mounts, live streams, playlist URLs.
- 0.9.2 defaults told to the user on 2027-01-01, no answer yet: slice 2 (start at 0:00 after a failed start; shuffle on or a pick after a finished round starts a new one), slice 3 (`link/../x`; hand-written `..` roots show tracks twice), slice 4 (Retry downloads again; `kept-*` folders stay; `$HOME` in the download folder is not expanded), slice 5 (told 2027-01-02: a click on a message presses nothing under it; "Details" opens Downloads above the open dialog), slices 6 to 16 (the rulings at the end of each plan; slice 7: Speed and Interface scale apply on release, a number still being typed is lost when the program is closed).
- 0.9.3: limits and findings not taken stand in slice-*-rulings.md of its run directory; dim text is raised in light themes only, 12 dark themes stay below 3:1 (offered to the user 2027-01-02).

## Blocked / open questions
Waiting for the user, not blocking: the hand checks; magnifier 230; video sound 239; whether YouTube downloads still stall since the proxy fix (189); 304 (left as is for now, user 2027-01-01); about 20 tracks with known tempo for 252; deleting the merged local branch `262-lent`; `yman init` for the merge driver path that `yman status` warns about.
