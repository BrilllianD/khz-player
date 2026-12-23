# Hand-check walkthrough after audit epic 193 (v0.6.0..main)

Walk through the hand checks owed after audit epic 193 together with the user: the agent prepares
the release build, sandbox and test media and watches logs, D-Bus and /proc; the user listens,
looks and clicks.

Checklist and setup: ~/mem/projects/khz-player/runs/khz-audit-193/hand-checks.md (blocks 0, A-F).
Owed by reviews: REM/MISC/SORT menu wiring (Slice 15a F1), real mpv video window (Slice 18),
PipeWire thread count while switching the default sink (D15, Slice 12), USB unplug and replug
(Slice 12). Plus user-visible Unreleased CHANGELOG items no test can judge (gapless AAC, Tempo
sample-rate joins, downloads, MPRIS cover).

- Done when: every item in the checklist is marked pass, fail with a filed yman bug, or skipped
  with a reason, and the Results section lists the build sha.
