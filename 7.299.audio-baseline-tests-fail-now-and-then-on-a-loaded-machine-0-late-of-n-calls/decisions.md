## 2027-01-02T01:41:05Z — claude

phase: -
decision: Late answers come from a source that is held until the engine gave up, not from random delays
why: under load the answer is there before the waiting thread wakes, so the clock cannot decide what is late; the assertion stays
evidence: measured: 48 busy loops on 4 CPUs, 0 of 9 runs green before, 20 of 20 after
result: open

