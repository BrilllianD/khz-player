# package.sh guard hardening follow-ups

From slice 8 review of yman 141 (319655c):
1. package.sh: check that `git rev-parse --show-toplevel` equals the packaged dir, so inherited GIT_DIR/GIT_WORK_TREE or a parent repo cannot be validated instead.
2. package-guard-test.sh no-git case: set GIT_CEILING_DIRECTORIES="$root" so a TMPDIR inside a repo does not break it, and match 'package.sh: git status failed' instead of 'git'.
3. package-guard-test.sh: scratch repos set core.excludesFile=/dev/null so a global ignore rule cannot hide stray.txt.
Checkable by scripts/package-guard-test.sh and shellcheck; no hand test.
