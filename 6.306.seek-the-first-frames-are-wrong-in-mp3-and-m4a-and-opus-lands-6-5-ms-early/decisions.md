## 2026-12-31T03:32:57Z — Bronnikov Aleksandr

phase: -
decision: Every seek in WebM and MKV opens the file anew, aims 12 s early and reads forward
why: symphonia-format-mkv 0.6.1 gives wrong packet times after a seek and keeps old packets; a patched copy would have to be maintained
evidence: measured: median 0.95 ms on a one-hour WebM, difference within 0.0005; seeks in place fail 8 tests
result: open

## 2026-12-31T03:32:57Z — Bronnikov Aleksandr

phase: -
decision: The decoder drops the Opus pre-skip itself instead of the libopus adapter
why: the adapter cuts it from the first packet after open only, so seeks land 312 frames early
evidence: measured: Ogg, MP4, WebM and chained Opus with 2.5 to 60 ms packets equal a straight decode within 0.0005
result: open

