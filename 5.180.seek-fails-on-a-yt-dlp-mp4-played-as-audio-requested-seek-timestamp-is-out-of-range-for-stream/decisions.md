## 2026-12-17T01:39:55Z — Bronnikov Aleksandr

phase: -
decision: Fix seek on multi-track mp4 by hiding every non-soun trak from symphonia: Decoder::open scans the mp4 box tree and wraps the file in a MediaSource that reads the 4cc of those trak boxes as 'free'
why: symphonia-format-isomp4 0.6.1 IsoMp4Reader::seek (demuxer.rs:671-729) seeks every track and returns the first OutOfRange, so any non-audio track shorter than the target fails the whole seek; no FormatOptions switch or API avoids that loop. Packet-skip fallback reads all video bytes up to the target (63 MB file); vendoring a patched symphonia adds a crate copy to maintain
evidence: inferred: code read of demuxer.rs:706-727 and stts find_sample_for_timestamp; error text matches SeekErrorKind::OutOfRange; real file has a 637 s text chapter track in a 2830 s file
result: open

## 2026-12-17T01:39:55Z — Bronnikov Aleksandr

phase: -
decision: The mp4 box scanner and the patching source live in a new private module src/audio/mp4.rs, not in decoder.rs
why: decoder.rs is already 1027 lines; the box parsing is a separate concern with its own unit tests
evidence: measured: wc -l src/audio/decoder.rs = 1027
result: open

## 2026-12-17T01:56:05Z — Bronnikov Aleksandr

phase: -
decision: Hide non-soun traks from symphonia by serving their trak type as free
why: isomp4 seek fails whole seek when a shorter extra track has no sample at target; skip-forward fallback reads all video bytes, vendoring means a crate copy
evidence: measured: fixture seek 0.5 s Ok, 2.0 s and 3.8 s Err out-of-range before fix
result: open

