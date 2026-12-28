# Undo for a deleted playlist

From the interface review:

- Problem: removed tracks come back with Ctrl+Z, a deleted playlist does not. The question before it
  shows two equal buttons, the deleting one first.
- Evidence: `k-confirm.png`; `confirm_dialog.rs`; deleting a list drops its undo entries. GNOME's
  guidelines ask for a question or an undo, and prefer undo because people click questions away
  (https://developer.gnome.org/hig/patterns/feedback/dialogs.html).
- Proposal: keep the deleted list in the undo stack and show "Playlist deleted, Ctrl+Z to undo".
  Name the action on the button and give it the warning colour.
- Size: medium. Could break: the list numbers held by the undo stack and by the running track.

Origin: entry 5 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
