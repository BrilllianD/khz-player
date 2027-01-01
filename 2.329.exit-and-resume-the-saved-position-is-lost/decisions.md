## 2027-01-01T18:53:18Z — Bronnikov Aleksandr

phase: -
decision: A SIGHUP after the first signal is ignored; a later SIGTERM or SIGINT ends the process at once; a signal ignored at the start stays ignored
why: A closing terminal can send SIGHUP twice and a logout SIGTERM and SIGHUP together; ending on the second would skip the save
evidence: inferred: documentation of bash and systemd, not measured
result: open

