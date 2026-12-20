## 2026-11-15T09:45:37Z — Bronnikov Aleksandr

linked plan file; priority 3 like 117

## 2026-11-27T21:15:40Z — Bronnikov Aleksandr

Epic 148 (Part C: native Opus, yt-dlp downloads, mpv video window) landed on main after 0.3.1 (c2a5fe8..cd30a20, 343 tests), so 0.4.0 will ship it too unless split out. Before the release: add milestone 2 entries to CHANGELOG Unreleased (only Part C is there), and add Part C hand checks to the manual list (Ctrl+L download end to end, cancel, .opus playback, video + Alt+V, Hyprland float/focus/q; see ~/.claude/plans/khz-partc/slice-12.md and slice-11-task-1-report.md). Decide 133 (config keys, now incl. [download]/[video]) before the tag.

## 2026-12-03T16:19:12Z — Bronnikov Aleksandr

State 2026-12-03: 133 (config contract) and 128 (ReplayGain cap) are done; man page (67) and Arch PKGBUILD landed. Remaining 0.4.0 blockers: the manual checks (14 from the outline, Part C end to end, Hyprland checks for slices 10/11) and CHANGELOG Unreleased entries for milestone 2 and the audit user-visible changes. Loose ends 127, 161-163, 144 and rustfmt of src/app/mod.rs are being fixed first (run dir ~/.claude/plans/khz-tails-2026-12/). New feature filed: 164 playback speed.

## 2026-12-17T02:22:59Z — Bronnikov Aleksandr

Part A done. Walkthrough before 0.4.0 recorded in ~/mem/projects/khz-player/notes/manual-checks.md; 167 closed. Seven failures filed and fixed as release blockers (171, 172, 173, 175, 179, 180, 181; run files ~/mem/projects/khz-player/runs/2026-12-17-walkthrough-fixes-*). Deferred: 174, 176, 177, 178. 0.4.0 released as afeefc0, tag v0.4.0 pushed. Next: Part B (0.5.0).

## 2026-12-20T10:26:36Z — Bronnikov Aleksandr

Handoff: Part A done (0.4.0 tagged); Part B mostly closed by the 2026-12-09 no-hand batch (70, 71, 73, 118, 65, 67, 100). Remaining work moved to the new next-session task and plan generic-coalescing-comet (0.5.0 + 0.6.0).

