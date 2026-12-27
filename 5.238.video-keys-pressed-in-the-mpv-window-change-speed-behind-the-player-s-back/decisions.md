## 2026-12-27T01:24:17Z — Bronnikov Aleksandr

phase: -
decision: Besides binding the 17 default keys, the mpv event thread puts speed, volume and mute back when mpv changes them itself (context menu, console)
why: Keys alone leave the right-click menu (Speed, Volume, Mute) and the backtick console able to desync the shown values; removing the menu would also lose track selection
evidence: measured: libmpv 0.42 loads context-menu and commands scripts; observing the three properties and writing the wanted value back settled at once, without a loop
result: open

## 2026-12-27T01:24:17Z — Bronnikov Aleksandr

phase: -
decision: Window keys use 'repeatable script-message'; no on-screen text is added in the video window
why: script-message does not repeat while held by default; on-screen feedback needs a new port call and is a separate wish
evidence: measured: key held 1 s gave 34 messages with the prefix, 1 without
result: open

