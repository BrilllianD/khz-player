## 2027-01-02T19:37:48Z — Bronnikov Aleksandr

phase: -
decision: The engine reports a file that ends or breaks before its first frame as LoadFailed; a gapless successor without a frame is dropped unannounced and fails on its own load. Under repeat one no failed load moves on.
why: One rule in the engine serves every path; skipping under repeat one would leave the track the user asked to repeat.
evidence: measured: a WAV of 0 frames gave Loaded and TrackEnded without a message and was reloaded 10 of 10 times under repeat one
result: open

