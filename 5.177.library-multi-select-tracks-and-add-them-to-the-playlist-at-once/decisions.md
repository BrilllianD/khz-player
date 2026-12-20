## 2026-12-20T11:29:06Z — Bronnikov Aleksandr

phase: -
decision: Library selection keyed by group node id or track index, stored in the panel Cache, cleared only on a library generation change; expansion walks the full tree in display order
why: Arena indices change on every rebuild; walking the tree gives display order independent of selection order (C8)
evidence: inferred: slice-16 plan fixes Row::Group(arena idx) and C7 stable ids
result: open

