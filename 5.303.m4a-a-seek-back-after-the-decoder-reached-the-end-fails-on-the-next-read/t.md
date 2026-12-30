# M4A: a seek back after the decoder reached the end fails on the next read

Found by the tests of 259, on an untouched file, not in the running player.

`Decoder::seek(0)` on an M4A whose packets were all read succeeds, but the next `next_frames` fails with "read error: malformed stream: isomp4: no atom pending read" (symphonia-format-isomp4 0.6.1: `next_packet` has ended its atom iterator, `seek` does not restart it).

Where a user could meet it, inferred from the code: the last track of a playlist, an M4A, a seek back or Previous in the last seconds, when the decoder is done but the output buffer still plays. With a next track in line the engine opens the file anew and is not affected.

- First: a test in the engine that shows it, or proves it cannot happen.
- Likely fix: `Decoder` opens the reader anew for a seek after the end.
- Done when: a seek back in the last second of an M4A plays on.
