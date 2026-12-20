## 2026-12-20T11:06:08Z — Bronnikov Aleksandr

phase: -
decision: Metainfo is also installed by the khz-player-git PKGBUILD (packaging/arch/PKGBUILD), not only the three C10 points
why: it ships the same desktop file and clones main, where the metainfo exists after this commit; leaving it out would make one of two Arch packages invisible to software centres
evidence: inferred: packaging/arch/PKGBUILD:52 installs khz-player.desktop like the local PKGBUILD
result: open

## 2026-12-20T11:06:08Z — Bronnikov Aleksandr

phase: -
decision: Key check validates the staged copy under its installed name with appstreamcli validate --no-net (no --strict), and ties the newest CHANGELOG version to a <release> entry
why: without --strict the check tolerates warning drift between local AppStream 1.2.3 and Ubuntu 24.04's 1.0.x while still failing on errors such as desktop-app-launchable-missing; the release tie keeps <releases> current
evidence: measured: appstreamcli 1.2.3 --no-net exits 3 on a component without <launchable>, exits 0 with --strict on the planned skeleton
result: open

## 2026-12-20T11:25:06Z — Bronnikov Aleksandr

phase: -
decision: Added a khz-player.metainfo.xml stand-in to make_full_repo in scripts/package-guard-test.sh, though Task 2 lists the guard test as unchanged.
why: package.sh now has a mandatory install of khz-player.metainfo.xml, so the existing tarball flag cases exited 1 in the scratch repo without the file; Task 3 will replace the stand-in with a copy of the real file.
evidence: measured: scripts/package-guard-test.sh printed FAIL: flag-no-arch exit 1, want 0 before the line and package-guard-test: all cases passed after it
result: open

## 2026-12-20T11:25:06Z — Bronnikov Aleksandr

phase: -
decision: Expanded the first <p> in the metainfo description beyond the plan's wording.
why: appstreamcli 1.2.3 --strict fails on the info hint description-first-para-too-short when the first paragraph is under 80 characters.
evidence: measured: appstreamcli validate --no-net --strict exit 3 with an info hint before, exit 0 after
result: open

## 2026-12-20T11:28:23Z — Bronnikov Aleksandr

phase: -
decision: Guard test redirects stderr as well as stdout when running the staged install.sh (>/dev/null 2>&1); the plan wrote only >/dev/null.
why: Exit status still decides and a failure prints the explicit FAIL line; update-desktop-database warned about the empty stub desktop file and polluted the otherwise clean guard-test output.
evidence: measured: first green run printed: Could not parse file ".../prefix/share/applications/khz-player.desktop": Key file does not have group "Desktop Entry"
result: open

