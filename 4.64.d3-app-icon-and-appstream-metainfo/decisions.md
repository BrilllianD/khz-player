## 2026-12-20T11:06:08Z — Bronnikov Aleksandr

phase: -
decision: Metainfo is also installed by the khz-player-git PKGBUILD (packaging/arch/PKGBUILD), not only the three C10 points
why: it ships the same desktop file and clones main, where the metainfo exists after this commit; leaving it out would make one of two Arch packages invisible to software centres
evidence: inferred: packaging/arch/PKGBUILD:52 installs khz-player.desktop like the local PKGBUILD
result: open

