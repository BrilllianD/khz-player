## In progress
Plan approved by the user 2026-12-29, run without the user: /home/bronnikov/.claude/plans/4d-groovy-hanrahan-of-d8bb929f-9a5c-45b2-bd2e-28bae239c2c9.md (0.7.2, 0.7.3, 0.8.0, 0.9.0, then a loop spike for 218; the agent releases each version itself). Pipeline: `orchestrate` skill, second review by codex on each slice.
- 0.7.2 is released: tag v0.7.2 (5148e0f), GitHub release, Arch package in ~/pkgs.
- 0.7.3 (epic 290), folder P = ~/.claude/plans/khz-0.7.3/ (outline.md, outline-constraints.md, slice-1.md to slice-6.md, all accepted; rulings at the end of each file win). Slices 1 (268), 2 and 3 (262) are done, their tasks closed.
- Slice 4 (286, 263) done: 9388d37, b993845, 1430445, 63339eb pushed, both reviews ruled on, tasks closed.
- Slice 5 (289) done: 2c78e32 pushed, both reviews ruled on, no fix wave needed, task closed.
- Slice 6 (269), base 2c78e32: Tasks 1 to 3 = fb026b8, 0843875, 6b3a958, all gated and pushed. Result 1: the pin is cleared, a one-shot `pactl` connection loses the move. The live test still fails under load at `system default, open` (25 of 60, older than this slice): task 294, not in 0.7.3. Reviewer Approved (4 minor, all taken), codex run 1: S5 taken as F1, the rest ruled out in P/slice-6-second-review-1.md. Fix = 85360ef, gated and pushed. Re-review and codex run 2 (P/slice-6-second-review-2.md) over 6b3a958..85360ef started 2026-12-30. Then rulings, evidence to 269, close it, release 0.7.3.
- 0.8.0 (epic 247), folder ~/.claude/plans/khz-0.8.0/: request.md, outline.md (5 slices, 14 tasks), outline-constraints.md. Read and accepted, rulings at its end.


## Next steps
3. Slice 6 (269), P/slice-6.md: Tasks 1 to 3 in order, then review with codex run 1. The load runs of Tasks 2 and 3 must not overlap builds.
4. Release 0.7.3 by the "Release steps" of the plan (uibox for the manual test: /mem/projects/khz-player/runs/khz-audit-193/tools/uibox/), hand-check list and its task.
5. 0.8.0 (settle 291 before 255; designers start after tag v0.7.3), 0.9.0 (248), loop spike for 218, then stop and report.

Final report to the user names:
- the defaults in the ruling sections of the slice plans and in the open questions of both outlines; 0.7.2 slices 1 to 4 had no second review; 293; the "Not checked" list of ~/.claude/plans/khz-0.7.2/manual-test-report.md; the installed player is khz-player-git 0.5.0, not the ~/pkgs package;
- 291 until fixed: do not scan or add folders while a drive inside a music folder is disconnected;
- 262: a real network mount was not tried; while paused, or while no audio output opens, the report about a stuck gapless successor waits; a hung reopen after the join is heard keeps the old title and clock up to 10 s; a revoke during a late first read of the successor in a Tempo chain changes the last 88 to 106 ms of the predecessor; one 21.4 ms gap in a control run did not recur in 10 repeats, cause unknown;
- 286, 263: a window closed under 820 points with the library on opens at its last width of 820 or more; the first start after the update may be too wide once; a drag that ends inside the 2 s wait saves only the library's width;
- 289: the row stands at the top of the list and is not marked; on a repeated opening one frame can show the old place;
- codex minors not taken: slice 2 S7 (run 1), S8 (run 2); slice 3 S3, S5 (run 1), S4 to S6 (run 2); slice 4 S1 (run 1), S1 to S3 (run 2); slice 5 S2 (run 1);

## Blocked / open questions
Waiting for the user, not blocking: hand checks 292 (0.7.2), 287 (0.7.1), 267 (0.7.0); magnifier 230; video sound 239; 189 needs a stalling link; design session of 218 (0.10.0); deleting the merged local branch `262-lent`.
