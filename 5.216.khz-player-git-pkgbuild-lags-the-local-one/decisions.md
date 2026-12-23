## 2026-12-23T01:22:56Z — Bronnikov Aleksandr

phase: -
decision: Git PKGBUILD placeholder pkgver set to 0.6.0 with no guard pinning it; guard compares whole depends/optdepends arrays by sourcing both PKGBUILDs
why: pkgver() overrides the placeholder; a version guard would break every release that forgets it; line greps miss the multi-line local array
evidence: inferred: recheck-g4 AY12 notes, packaging/arch/PKGBUILD:23-29
result: open

