## 2026-12-08T21:40:44Z — Bronnikov Aleksandr

phase: -
decision: Playlist part: sort_by and randomize share a private reorder_by_path(&mut self, reorder: impl FnOnce(&mut Vec<Track>)) holding the path-based remap; randomize does not call sort_by with a random comparator
why: Random comparator is not a uniform shuffle and may panic on inconsistent order; a closure helper keeps today's shuffle and removes the 14 duplicate lines
evidence: inferred: src/playlist.rs:298-317 and :418-434 differ only at :308 vs :425
result: open

## 2026-12-08T21:45:11Z — Bronnikov Aleksandr

phase: -
decision: search::matches expects an already-lowercased hay; callers lowercase (jump: display_name().to_lowercase(), library: cached haystack)
why: library hay is cached lowercased; lowercasing inside matches would redo it per keystroke
evidence: inferred: src/ui/library_panel.rs:51-61 haystack lowercases, refresh caches it in Cache.hay
result: open

## 2026-12-08T21:45:11Z — Bronnikov Aleksandr

phase: -
decision: time_text takes plain values (stopped, remaining, pos, dur, drag), not &App
why: testable without an App, same pattern as seek_time_at
evidence: measured: src/ui/main_panel.rs:361 seek_time_at is pure and tested at :400
result: open

