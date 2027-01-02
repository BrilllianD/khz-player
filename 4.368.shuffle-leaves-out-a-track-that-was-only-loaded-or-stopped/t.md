# Shuffle leaves out a track that was only loaded or stopped

Found by the manual test of 0.9.2 (D5); the same in 0.9.1.

Steps: a list of six, a track loaded or stopped, switch shuffle on, double click another row, let the round end. Seen: 1,4,2,5,3, stop (6 is missing) and 1,4,5,2,6, stop (3 is missing): the stopped track counts as played.
- Where: src/playlist.rs
- Done when: a round plays every track of the list once, covered by a test with a loaded and with a stopped track.
