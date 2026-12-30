# A local track picked after a file on a hung mount starts only after 5 s

Found by the hand checks of 0.7.0 (item 3) on 0.9.0, with an sshfs mount whose process was stopped.

Steps: start the player, play a local track, pick a file on the hung mount, then within 5 s pick a local track that was not played in this run. Expected: it plays at once. Seen: it starts about 5 s after the pick of the hung file. Reproduced twice, each in a fresh player. A path probed before starts in 0.3 s.

Cause, from the code: a request waits for the video probe of its path, probes run one at a time, and the hung file holds the slot until PROBE_DEADLINE (5 s, src/app/transport.rs). For the same reason the message for a hung file that was not probed yet comes after about 15 s, not 10.

- Done when: a local track picked while another file's probe hangs starts at once, with a test.
