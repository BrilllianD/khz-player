# Alt+V does not raise the video window on Hyprland (Wayland)

Found in the 0.4.0 manual walkthrough (2026-12-17, release build of a3ce464), check C3. With the video window (app-id khz-player-video, libmpv, mpv 0.42.0) open behind or beside the player, Alt+V in the focused khz-player window does nothing visible.

Cause: src/video/player.rs raise() toggles the mpv property ontop true/false. Its own comment says this works on X11 only; on Wayland xdg-shell has no stacking control, so Hyprland ignores it. The target desktop is Omarchy (Hyprland, Lua config).

Options for the designer: request an xdg-activation token from the player window (winit) and hand it to the mpv window; or, on Hyprland only, focus the window through Hyprland IPC (socket in /run/user/1000/hypr/; the Omarchy Lua config needs the dispatch form hl.dsp.focus({ window = "class:^(khz-player-video)$" }) rather than the classic focuswindow syntax); fall back to the current ontop toggle elsewhere. Keep focus-steal rules: raising on Alt+V is user-initiated, so taking focus is acceptable.

Side note from the same check: when the mpv window itself has focus, Alt+V is mpv's built-in binding ("Secondary Subtitles" OSD). Consider binding Alt+V in the mpv window to the same raise/no-op so the key means one thing.
