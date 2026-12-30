## 2026-12-30T19:54:19Z — Bronnikov Aleksandr

on it

## 2026-12-30T19:59:55Z — Bronnikov Aleksandr

Downloads take the GNOME proxy when the process has no proxy variables; messages also go to ~/.local/state/khz-player/khz-player.log. Checked end to end in a sandbox: a YouTube download without proxy variables finished, a failed one left its cause in the log. Temporary ~/.config/yt-dlp/config is removed after the user installs the new build.

