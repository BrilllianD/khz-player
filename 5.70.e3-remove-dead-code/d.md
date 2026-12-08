## 2026-12-08T21:39:44Z — Bronnikov Aleksandr

Config fields and thiserror removed (869c61b); toast part waits for slice 6 of khz-nohand.

## 2026-12-08T22:14:13Z — Bronnikov Aleksandr

khz-nohand slices 2 and 6: dead config fields and thiserror dropped (869c61b); non-failure toasts go through App::notice logged at info (ddb57f3). cargo test 444 passed, clippy clean.

