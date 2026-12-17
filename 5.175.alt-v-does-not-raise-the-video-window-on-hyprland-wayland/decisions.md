## 2026-12-17T01:39:07Z — Bronnikov Aleksandr

phase: -
decision: Hyprland raise: send the Lua form hl.dsp.focus({ window = "class:^(khz-player-video)$" }) first over .socket.sock; only when the reply is neither 'ok' nor starts with 'warning:' send the classic 'focuswindow class:^(khz-player-video)$'. Runs on a short-lived thread with 500 ms read/write timeouts; ontop toggle stays off Hyprland. mpv Alt+v bound to 'ignore'.
why: No reliable way to detect the config form up front; the reply tells: on the Lua config an unmatched window replies 'warning: ... window not found', a bad form replies 'error: ...'. Thread keeps the UI thread free even on a hung socket.
evidence: measured: Hyprland 0.57.2 socket replies via socat: Lua form with no window -> 'warning: =[C]:-1: hl.focus: window not found'; classic form -> 'error: 3 ... ')' expected near 'class''; 'version' works with and without leading '/'
result: open

## 2026-12-17T02:12:11Z — Bronnikov Aleksandr

phase: -
decision: Hyprland focus via socket on a background thread, Lua form first then classic
why: ontop is ignored on Wayland; thread keeps UI free on hung socket
evidence: measured: Lua dispatch replies warning:, classic form errors on Lua config
result: open

