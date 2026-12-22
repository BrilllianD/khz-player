# Docs: design.md, README speed_mode and the man page

design.md's `Command` enum has no `SetSpeed`/`SetSpeedMode` and names `SeekRel(i64)`; the module
layout misses views.rs, sink_watch.rs, stretch.rs, mp4.rs, hypr, ui_state, speed_mode and
library_view; README says pitch follows for `]`/`[` and never mentions `speed_mode` (AY13). The
man page KEYS miss Ctrl+F, `]`/`[` and Backspace (AY11).

- Where: `docs/design.md:44-50,82,102-111`, `README.md:147,253`, `khz-player.1`
- Done when: the design.md Command/Event block matches `src/audio/mod.rs:75-146` variant by
  variant, README documents `speed_mode`, and the man page lists the 0.5.0 and 0.6.0 keys.
