## 2027-01-02T19:37:48Z — Bronnikov Aleksandr

phase: -
decision: The engine reports a file that ends or breaks before its first frame as LoadFailed; a gapless successor without a frame is dropped unannounced and fails on its own load. Under repeat one no failed load moves on.
why: One rule in the engine serves every path; skipping under repeat one would leave the track the user asked to repeat.
evidence: measured: a WAV of 0 frames gave Loaded and TrackEnded without a message and was reloaded 10 of 10 times under repeat one
result: open

## 2027-01-02T19:37:48Z — Bronnikov Aleksandr

phase: -
decision: The count of failed loads is reset by an end of a track, a gapless join and a pick, no longer by Loaded.
why: Loaded comes before the first frame, so a list of files without a frame would never stop under repeat all.
evidence: inferred: Loaded is sent when the file opens, before decoding
result: open

