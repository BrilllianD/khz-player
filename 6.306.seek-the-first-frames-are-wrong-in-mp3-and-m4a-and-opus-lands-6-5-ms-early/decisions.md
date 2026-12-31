## 2026-12-31T03:32:57Z — Bronnikov Aleksandr

phase: -
decision: Every seek in WebM and MKV opens the file anew, aims 12 s early and reads forward
why: symphonia-format-mkv 0.6.1 gives wrong packet times after a seek and keeps old packets; a patched copy would have to be maintained
evidence: measured: median 0.95 ms on a one-hour WebM, difference within 0.0005; seeks in place fail 8 tests
result: open

