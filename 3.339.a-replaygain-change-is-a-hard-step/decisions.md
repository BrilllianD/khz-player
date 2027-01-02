## 2027-01-02T01:41:05Z — claude

phase: -
decision: A changed gain is reached over 10 ms; a gapless join inside one recording in Track mode keeps its step
why: the join step is the behaviour of 0.9.1 and a test pins it bit for bit; a ramp there would blur the start of each track
evidence: measured: prototype, largest jump 0.375 without the ramp against 0.030 with it
result: open

