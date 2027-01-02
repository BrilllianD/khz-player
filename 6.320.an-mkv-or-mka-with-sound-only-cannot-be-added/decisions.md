## 2027-01-02T00:19:26Z — claude

phase: -
decision: A folder adds no MKV, only MKA; a sound-only MKV is added when it is picked itself or stands in an M3U
why: opening every MKV of a folder would read each film there
evidence: inferred: src/library/adder.rs; a folder add walks by extension
result: open

