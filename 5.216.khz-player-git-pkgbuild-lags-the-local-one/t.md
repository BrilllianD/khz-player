# khz-player-git PKGBUILD lags the local one

The git PKGBUILD has no `fontconfig` dependency and `package()` installs no LICENSE (AY12).

- Where: `packaging/arch/PKGBUILD:9`
- Done when: depends and `package()` match the local PKGBUILD.
