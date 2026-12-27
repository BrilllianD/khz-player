# Engine: a mount that dies during a track blocks the engine thread

Found by reading the code while planning 234, not reproduced. 234 moves only the opening of a picked file off the engine thread. Reads and seeks in a file that is already open stay on it, so a mount that stops answering in the middle of a track still blocks the player until it answers. The reopen in `seek_heard` (a seek in the last 0.3 s before a gapless join) has the same problem.

- Where: `fill`, `seek` and `seek_heard` in src/audio/engine.rs.
- Done when: with the current file on a hung mount, another track can be picked and plays.
