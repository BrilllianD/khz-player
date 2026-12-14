# Ctrl+V corner cases left after 166: suspend modifiers, modified chords, held V across suspend

Follow-up of yman 166 (slice range 319655c..6cebb35). Re-review and second review run 2 left these Ctrl+V corner cases in src/shortcuts.rs; each needs a multi-frame test through `frames`:

1. `suspend` resets the modifiers to none instead of reading the current input. If Ctrl is still held from a text-field frame and a Ctrl+V Paste comes in the first `collect` frame back, the Paste is not marked. Releasing Ctrl before V then lets a V autorepeat fire Stop. Fix: store `VState { mods: ctx.input(|i| i.modifiers), ..Default::default() }`.
2. Ctrl+Shift+V and Ctrl+Alt+V: the modified Paste is ignored. Releasing the modifiers before V lets an autorepeat fire Stop, or lets the unmatched V release fire StopAfterCurrent. Track the rejected chord until V is released.
3. A V held across suspended frames: once shortcuts resume, its release can toggle StopAfterCurrent by mistake.
4. A modified, unmatched V release can clear a StopAfterCurrent that a valid Ctrl+V release already queued in the same frame. Only a qualifying release should set the flag.
5. The tests added in 6cebb35 use their own `steps` helper and not `frames`. Route them through `frames`.

These were left for later because each one needs an unusual key sequence. The main Ctrl+V fix (166) is in place.
