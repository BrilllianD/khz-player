## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: App::new and App::for_test share one private App::build(Parts) holding the struct literal; for_test runs none of the start-up side effects
why: one struct literal keeps test and real App fields in step; start-up sends stay in new for the source-grep test until Slice 9
evidence: measured: src/app/events.rs:1358-1363 greps the body of pub fn new for the Rate send
result: open

## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: Under cfg(test) config::project_dirs returns None, so config, data, art cache and download temp paths fall back to the temp dir in every unit test
why: an App test that reaches save_now or adder::start would otherwise write the user's real config.toml or library.db
evidence: measured: src/app/persist.rs:39-43 Config::save, src/app/playlists.rs:83 db::default_path
result: open

## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: AudioHandle::engine_stopped treats a handle with no engine thread as running (is_some_and instead of is_none_or)
why: for_test has no thread; production only has None during Drop
evidence: measured: src/audio/mod.rs:250 and :404 (only take of thread)
result: open

