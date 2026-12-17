# Second launch with files must play the first one even while playing

Found in the 0.4.0 manual walkthrough (2026-12-17, check D3). With khz-player playing, `khz-player FILE` adds FILE to the playlist but does not play it. --help, the man page (khz-player.1) and README promise: "Adds the arguments to the current playlist and plays the first one."

Cause: the second instance forwards the files over MPRIS OpenUri (one call per file), and src/app/events.rs open_uri_plays() follows the MPRIS spec: start only when playback is stopped (plus play_add_pending for the multi-file forward).

User decision 2026-12-17: files opened through a second launch (command line, file manager .desktop Exec) play the first one at once, like Winamp; release blocker for 0.4.0. MPRIS OpenUri from other clients (playerctl open, other apps) keeps the spec behaviour. So the forward needs to be distinguishable from a plain OpenUri, e.g. a private method on a khz-player D-Bus interface that takes the whole argument list in one call (also removes the one-call-per-file ordering and the play_add_pending heuristic), with OpenUri left as is. Raise the window as today. Tests: forward while Playing, Paused and Stopped plays the first forwarded file; plain OpenUri while Playing only appends.
