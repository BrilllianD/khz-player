# Live test: the system default output opens on the old sink under load

Under CPU load the live test `named_output_stays` (`src/audio/sink_pin.rs`, mod tests) fails at "after system default, open": it loads sink A again, sets the default to A at once, opens the system default output and looks a second later. The stream is on B instead of A.

Measured 2026-12-30 (private PipeWire session, null sinks, four sessions at once with four busy loops each, other builds running):
- test of 6b3a958: 25 of 60 runs;
- test of 0843875: 13 of the 40 runs that got to this step, so 6b3a958 did not bring it in;
- with extra `pactl` calls around the step and one more second before the look: 0 of 60. It depends on timing; that is not a proof of a fix.

Not known: whether the stream moves to A later, and whether the test's own sequence (default set right after `load-module`), the sound server or kHz is at fault. The sink pin does not run here (`open_output(None)`).

First check: in failed runs, record `pactl get-default-sink`, the stream's sink and its `target.object` for several seconds. Default A with the stream staying on B would matter to a user who plugs in a device; a default that never became A is the test's or the server's doing.

Private session only, never the user's own sound session. Outputs: `~/.claude/plans/khz-0.7.3/slice-6-task3-*.txt`; script: appendix of `~/.claude/plans/khz-0.7.3/slice-6.md`.

Done when: the cause is known, and the step holds in 60 loaded runs or kHz's part is ruled out.
