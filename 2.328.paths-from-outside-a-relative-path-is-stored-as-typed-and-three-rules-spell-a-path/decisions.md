## 2027-01-01T19:13:27Z — Bronnikov Aleksandr

phase: -
decision: Scanner gets library folders as written, walks the resolved ones and keeps rows under a written spelling that differs
why: 0.9.1 stored rows under the written spelling (.., relative, //); resolving the root alone would let a full scan delete them
evidence: measured: in a throwaway copy the rows were deleted when any of the three protections was removed
result: open

## 2027-01-01T19:13:27Z — Bronnikov Aleksandr

phase: -
decision: is_below rejects a path whose rest after the folder holds .., also for downloads and views
why: such a path may leave the folder; scanner already rejected it
evidence: measured: unit tests of the prototype
result: open

## 2027-01-01T19:13:27Z — Bronnikov Aleksandr

phase: -
decision: In an M3U a leading ~ stays a folder name: base.join first, then resolve
why: keeps today's meaning of a local name in a list
evidence: measured: test in the prototype
result: open

