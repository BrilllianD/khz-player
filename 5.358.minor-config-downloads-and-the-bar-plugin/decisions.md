## 2027-01-01T19:31:26Z — Bronnikov Aleksandr

phase: -
decision: 358.2: the title is made one line by --replace-in-metadata title '[\r\n]+' ' ' and not by an escaped print with a decoder in the player.
why: No JSON package is a direct dependency, and the tag in the file gets the same title.
evidence: measured: yt-dlp 2026.12.12 prints one KHZ|T line for a title with CR LF, without the option four lines
result: open

