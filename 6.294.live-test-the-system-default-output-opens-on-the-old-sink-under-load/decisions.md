## 2027-01-02T02:38:16Z — claude

phase: -
decision: A default sink that changes while the player starts causes one reopen; the first default seen is compared with the sink that was opened
why: The test opened 2 to 5 ms before the server really changed the default, and the player had the same gap: it stayed on the old sink until the next change
evidence: measured: 32 of 60 loaded runs failed before, 60 of 60 passed with the wait; 4 of 60 opens hit the gap and all 4 moved after one reopen
result: keep

