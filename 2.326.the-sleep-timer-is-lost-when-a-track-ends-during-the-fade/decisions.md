## 2027-01-01T18:53:18Z — Bronnikov Aleksandr

phase: -
decision: A file that is being opened counts as playing for the sleep timer
why: Between two tracks the player is stopped for a moment; the timer took that for a pause by the user
evidence: measured: the test of a track end in the fade failed before the change and passed after it in a throwaway build
result: open

