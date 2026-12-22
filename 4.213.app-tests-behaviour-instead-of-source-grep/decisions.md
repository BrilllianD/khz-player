## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: App::new and App::for_test share one private App::build(Parts) holding the struct literal; for_test runs none of the start-up side effects
why: one struct literal keeps test and real App fields in step; start-up sends stay in new for the source-grep test until Slice 9
evidence: measured: src/app/events.rs:1358-1363 greps the body of pub fn new for the Rate send
result: open

