## 2027-01-02T00:16:54Z — claude

phase: -
decision: A file without a length gets a message on a press of the seek bar, its length is not searched for
why: finding the length costs a full read at each start, for rare stream recordings
evidence: inferred: src/audio/decoder.rs, src/ui/main_panel.rs
result: open

## 2027-01-02T00:16:54Z — claude

phase: -
decision: The report that MPRIS does not seek without a length is dropped
why: the player sends the seek and the engine moves to 3 s; the client probably refused
evidence: measured: WebM without a length through the engine, build of 9067054
result: open

