# Audio baseline tests fail now and then on a loaded machine: "0 late of N calls"

A full `cargo test` run failed in `audio::engine::tests::baseline::a_late_revoke` and `::one_track`, both with "0 late of N calls" (src/audio/engine/tests/baseline.rs:176), at a load average of 37 (other builds on the machine). The 18 baseline tests alone and a second full run passed. Seen once, 2026-12-30, at 51f8f1e; src/audio was not touched.

The check wants at least one late call, so it looks like the setup of the test and not the sound that fails. Not analysed.

Report: ~/.claude/plans/khz-0.8.0/slice-1-task-3-report.md.
