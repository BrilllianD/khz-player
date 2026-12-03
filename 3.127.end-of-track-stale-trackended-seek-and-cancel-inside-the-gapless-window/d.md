## 2026-12-03T16:56:49Z — Bronnikov Aleksandr

be6bfb0 (load tokens: app-assigned LoadToken echoed in Loaded/Advanced/TrackEnded/Seeked/LoadFailed, app drops mismatches; multi-successor list for Advanced), c619168 (Seek/SeekRel/Play inside the gapless window act on the predecessor; PrefetchNext(None) there ends it with TrackEnded and no Advanced), 6634974 (review minors: keep transition on failed reopen, Seek/Play window tests, one CHANGELOG bullet). After LoadFailed both sides hold nothing loaded. Accepted: Seek/SeekRel/Play are no-ops for < 0.3 s in the drain after a revoked successor.

