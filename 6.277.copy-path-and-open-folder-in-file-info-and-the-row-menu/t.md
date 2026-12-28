# Copy path and Open folder in File info and the row menu

From the interface review:

- Problem: a user who finds a wrong file cannot get to it. File info shows the path but cannot copy
  it; neither it nor the row menu opens the folder.
- Evidence: `a-info.png`; `info_dialog.rs` has only Close.
- Proposal: "Copy path" and "Open folder" in both places.
- Size: small. Could break: nothing in playback; opening a folder needs a file manager, so its
  absence must give a message.

Origin: entry 7 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
