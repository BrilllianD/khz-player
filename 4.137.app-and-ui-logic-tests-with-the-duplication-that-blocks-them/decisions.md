## 2026-12-08T21:40:44Z — Bronnikov Aleksandr

phase: -
decision: Playlist part: sort_by and randomize share a private reorder_by_path(&mut self, reorder: impl FnOnce(&mut Vec<Track>)) holding the path-based remap; randomize does not call sort_by with a random comparator
why: Random comparator is not a uniform shuffle and may panic on inconsistent order; a closure helper keeps today's shuffle and removes the 14 duplicate lines
evidence: inferred: src/playlist.rs:298-317 and :418-434 differ only at :308 vs :425
result: open

