## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: package.sh refuses a dirty tree or HEAD without tag v<version> before any docker call; pushes to main run a cargo build --release --locked --no-default-features job on ubuntu-22.04, not package.sh
why: package.sh would fail its own tag guard on untagged main commits
evidence: inferred: scripts/package.sh:12, .github/workflows/ci.yml:26
result: open

## 2026-12-08T21:45:45Z — Bronnikov Aleksandr

phase: -
decision: package.sh guard compares git rev-parse refs/tags/v<version>^{commit} with HEAD; no fetch-tags on checkout
why: peeling covers lightweight and annotated tags and the tag-push checkout fetches the pushed tag ref; avoids unanchored tag-list matching
evidence: inferred: actions/checkout@v4 tag-push refspec, git rev-parse docs
result: open

