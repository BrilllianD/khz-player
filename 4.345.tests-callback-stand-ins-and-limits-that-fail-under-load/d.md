## 2027-01-01T19:27:09Z — claude

Seen on 2027-01-01 while the full suite ran beside other builds: audio::engine::tests::baseline::pause_and_resume failed once with '0 late of 85 calls', then passed alone and in the repeated full run. Look at it in slices 13 and 14.

## 2027-01-02T00:00:11Z — claude

Seen in slice 6 of 0.9.2: audio::engine::tests::baseline::a_chained_ogg failed once under parallel load ("0 late of 93 calls") and passed when run again. baseline::pause_and_resume is known to do the same. Slice 14 should look at both.

## 2027-01-02T06:36:07Z — claude

0.9.2 slice 13

## 2027-01-02T07:22:13Z — claude

The callback half is done in 654037f: one helper, compared with the real callback. The time limits of the download and watcher tests are left (slice 14).

## 2027-01-02T08:37:26Z — claude

Done in 0.9.2: one callback helper (654037f); the download and watcher tests use the real stall limit with a movable clock, other limits end only a hang (479c7f9, affebb6, 60f88f3). Green idle and while the process is stopped for 700 ms again and again. Limit: a_finished_pin_closes_both_connections fails when stops come closer than 500 ms.

