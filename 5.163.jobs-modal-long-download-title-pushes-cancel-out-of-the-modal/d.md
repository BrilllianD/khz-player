## 2026-12-03T16:49:09Z — Bronnikov Aleksandr

ec67395 + b2063da. Root cause differed from the review note: in egui 0.36 a non-last Grid column gets the previous frame's width or the 40 px min cell size, so long titles collapsed to ~40 px rather than overflowing. Title and state cells now get fixed 280/130 px columns, elided; test long_row_fits_modal_width checks Cancel stays inside a 520 px container and the title gets its width. Hand check with a real long title still pending for the user.

