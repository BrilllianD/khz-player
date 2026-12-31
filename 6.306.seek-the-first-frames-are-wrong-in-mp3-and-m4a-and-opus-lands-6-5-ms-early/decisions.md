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

## 2026-12-31T03:33:34Z — claude

phase: -
decision: Lead before a seek target: 0.2 s, but 0.4 s for Opus and 2.5 s for MP3 below 32 kHz
why: 0.2 s leaves wrong sound after a seek in 8 of 10 Opus and 36 of 48 low-rate MP3 test files; the user's aim was exact sound within 10 ms. Decided by the agent, to be named in the final report
evidence: measured: designer's table in slice-5.md, medians 0.1 to 4.6 ms on one-hour files
result: keep

