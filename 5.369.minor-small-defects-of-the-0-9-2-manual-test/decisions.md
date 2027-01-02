## 2027-01-02T19:37:48Z — Bronnikov Aleksandr

phase: -
decision: 369.5: after a scan only grey rows at or under what it read are looked up again, through AddTarget::Fill.
why: A damaged file elsewhere keeps its grey, and a dead drive outside the library folders cannot hold up the add job.
evidence: inferred: a full scan covers all library folders, a watcher scan only the changed ones
result: open

## 2027-01-02T20:22:27Z — Bronnikov Aleksandr

phase: 0.9.3 slice 2 design
decision: Item 4: text_dim is raised to 3:1 (MARK_CONTRAST) on bg, bg_dark, panel and bg_darker, not to 4.5:1
why: At 4.5:1 only 2 of 24 built-in themes and not the Winamp palette keep their dim colour, and in catppuccin-latte and rose-pine dim text becomes almost as strong as normal text; 3:1 is what dim row text already uses
evidence: measured: 24 built-in themes; at 3:1 seven dark themes, lupine and Winamp stay, white goes from 1.00 to 3.46
result: open

## 2027-01-02T20:22:27Z — Bronnikov Aleksandr

phase: 0.9.3 slice 2 design
decision: Item 2: the message keeps the reason of the first file as its text, N lives in Severity::Skipped(N), and ' (and N more)' is added when it is painted; each further failure renews its time and makes it the newest
why: Nothing parses message text, and a run longer than five seconds keeps the reason of the picked file
evidence: measured: seven junk files in the headless box gave one message
result: open

## 2027-01-02T20:25:27Z — claude

phase: -
decision: 369.4: the dim text is raised to 3:1 in light themes only
why: the item names the light theme white, and the approved plan lists the colours of dark themes as not to break; 12 dark themes stay under 3:1
evidence: measured: tokyo-night 2.35, white 1.00 to 3.46 after the change
result: open

