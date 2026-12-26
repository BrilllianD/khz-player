# Engine: opening a track on a hung mount blocks the engine thread

Found while planning yman 221 (by reading the code, not reproduced); it existed before that work.

`Engine::load` opens the file on the engine thread. When the file sits on a mount that does not answer, the engine blocks: playback is silent until the mount answers, and tracks picked meanwhile wait too. Prefetch is not affected, it opens files on its own thread.

- Where: `Engine::load` in src/audio/engine.rs.
- Done when: a track on a hung mount does not stop the user from playing another one, and the player reports the file that does not answer.
