## 2027-01-02T00:16:54Z — claude

phase: -
decision: A file without a length gets a message on a press of the seek bar, its length is not searched for
why: finding the length costs a full read at each start, for rare stream recordings
evidence: inferred: src/audio/decoder.rs, src/ui/main_panel.rs
result: open

