## 2027-01-01T18:07:23Z — claude

User, 2027-01-01: of the minor tasks, 0.9.2 takes only items in code it changes anyway and with a visible effect. From this task: 1, 4, 5. The rest waits until after 0.9.2; do not close the task with the release.

## 2027-01-02T02:07:40Z — claude

Item 5 (stale Hyprland signature, Alt+V) leaves 0.9.2. Measured while designing it: mpv's ontop raises a window only on X11, so the planned fallback would change nothing on Hyprland. What would help is to look for the running Hyprland instance under the runtime folder when the connect fails. Item 4 (short Paused at the end of a video) is confirmed with libmpv of mpv 0.42.0, pause comes before eof-reached in 12 of 12 runs, and is fixed in 0.9.2.

## 2027-01-02T02:55:36Z — claude

Item 1 (damaged packets) is in work: slice 9 of 0.9.2, Task 4.

## 2027-01-02T04:29:34Z — claude

Item 1 (damaged packets) is done: slice 9 of 0.9.2, 40103ef, 71b3a93, 5feb02d. A limit stays in Ogg: yman 365.

## 2027-01-02T14:35:05Z — claude

0.9.2 slice 15: item 4 is done (cc58646, both orders and real playback). Item 5 is left out: mpv's ontop toggle works only on X11, so it is no fallback under Hyprland; its Done when needs another way.

