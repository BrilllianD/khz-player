# Minor: packaging and install

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. A relative `PREFIX` installs into the unpacked archive. The script changes to its own folder before it uses `PREFIX`, so `PREFIX=out ./khz-player-x/install.sh` writes to `khz-player-x/out` and not to `./out`, without a warning. `--uninstall` with the same value from the same place looks in the same wrong folder. The `cd` also lacks `CDPATH=''` and `--`, which the sibling scripts have. The guard tests use absolute prefixes only.
   - Where: scripts/install.sh:31, scripts/install.sh:32
   - Done when: a guard test that runs install.sh from another folder with `PREFIX=out` finds the files in `./out`, or gets a clear refusal.

2. The fallback version in the PKGBUILD is bumped by hand and not checked. The header says that the file needs no edit for a release, but a direct `makepkg` uses the fallback `0.9.1`. After the next release it gives the package an old version. The guard test checks neither this value nor Cargo.toml against the newest CHANGELOG version.
   - Where: packaging/arch/khz-player/PKGBUILD:19
   - Done when: the PKGBUILD reads the version from Cargo.toml, or the guard test fails on a difference.

3. A direct `makepkg` leaves files that block package.sh. Without `BUILDDIR`, makepkg puts `src`, `pkg` with the build output and the package next to the PKGBUILD. `.gitignore` covers only `/target` and `/dist`, so package.sh then refuses the tree as not clean.
   - Where: packaging/arch/khz-player/PKGBUILD:44, .gitignore:1
   - Done when: these names under packaging/arch are ignored by git.

4. Uninstall removes only the files of the archive at hand. The list comes from the unpacked archive. A file that an older version installed and a newer one renamed or dropped stays in the prefix.
   - Where: scripts/install.sh:33
   - Done when: the install writes a list of its files and uninstall reads it, or README says to uninstall with the archive of the installed version.

5. The qmllint config names a check that does not exist here. The comment says "Enforced in CI by test/shell.d/qmllint-test.sh". This repository has no such file and, by CLAUDE.md, no CI.
   - Where: contrib/omarchy-plugin/.qmllint.ini:2
   - Done when: the comment says how qmllint is run here.
