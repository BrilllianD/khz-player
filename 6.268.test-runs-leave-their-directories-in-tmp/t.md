# Test runs leave their directories in /tmp

`config::test_dir` creates `/tmp/khz-test-<pid>-<name>` and nothing removes it; `src/audio/decoder.rs` does the same with `khz-fixture-<pid>`. One `cargo test` leaves about 125 directories. On 2026-12-28 about 14000 of them (57000 inodes) helped to fill /tmp, a tmpfs with 1048576 inodes, and a guard-test run failed with "No space left on device".

Done when: after `cargo test` no `khz-test-*` or `khz-fixture-*` directory of that run is left, a failed test may keep its own.
