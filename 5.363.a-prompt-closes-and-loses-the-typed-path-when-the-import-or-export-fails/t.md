# A prompt closes and loses the typed path when the import or export fails

Found by the reviewer of slice 6 of 0.9.2 by reading; 0.9.1 does the same. Not part of 0.9.2.

- Steps: open "Import M3U" or "Export M3U", type a long path with a mistake, click OK.
- Actual: a message names the error and the prompt is gone, so the path must be typed again.
- Expected: the prompt stays open with its text, as for an empty text.
- Where: src/app/mod.rs, App::submit_prompt returns true for every kind; import_m3u_as_new and export_m3u return nothing.
- Done when: a test submits a path that cannot be read and one that cannot be written, and the prompt is still open with the same text.
