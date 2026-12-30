# A folder change clears the selection in the library

Found in the manual test of 0.8.0 (~/.claude/plans/khz-0.8.0/manual-test-report.md, observation 1). With watching on, any change in any music folder rebuilds the library and clears the selection, also when the change is in another album. It can happen while the user is selecting.

Where: refresh in src/ui/library_panel.rs clears sel on a new library_gen; rows are keyed by library index.
Wanted: tracks that are still in the library stay selected, by path, and the cursor stays on its track.
Done when: a test changes one file while several tracks of another album are selected, and the same paths are selected afterwards.
