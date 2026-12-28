# Error messages: bottom of the window, plain words, way to Downloads

From the interface review:

- Problem: in the player alone, two failed downloads cover the time, title, volume and seek bar. The
  text is the raw tool message ("HTTP Error 502: Bad Gateway (caused by <HTTPError 502…"), and it
  does not lead to Downloads, where Retry is.
- Evidence: `b-toasts.png`; toasts are drawn from the top of the window and let clicks through.
- Proposal: show them at the bottom, one plain sentence first ("Download failed: the server did not
  answer"), a "Details" button that opens Downloads.
- Size: medium. Could break: toasts ignore clicks on purpose (test `toasts_let_clicks_through`);
  only the button may take them.

Origin: entry 2 of slice-15-ux-review.md (attached to 226), picked by the user on 2026-12-28. Shots named here are in /tmp and may be gone.
