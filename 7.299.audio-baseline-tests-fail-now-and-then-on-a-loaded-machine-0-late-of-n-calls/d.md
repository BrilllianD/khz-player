## 2026-12-31T03:13:40Z — claude

Seen again on 2026-12-31 at 12fb2c6 with parallel builds: a_seek_back_over_a_link, "0 late of 156 calls" at src/audio/engine/tests/baseline.rs:949; passed when run again alone.

## 2027-01-02T06:36:17Z — claude

0.9.2 slice 13

## 2027-01-02T07:22:13Z — claude

a9b89b2: the cause was the test, which raced real delays against a 500 us wait. Late answers now come from a read held on purpose. 10 of 10 runs are green with 48 busy loops on 4 CPUs; before, 1 of 3 failed.

