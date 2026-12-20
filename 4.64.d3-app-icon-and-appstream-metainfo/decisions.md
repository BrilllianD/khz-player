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

