# Minor: UI seams, dialog state, key names, tab clicks, MIME list

Minor findings (🔵) of the audit, grouped by area. They were reported from reading the code and were not verified by a second reader, so check each one before changing anything, and drop the ones that no longer hold. Each numbered item has its own place and its own check. The task is done when each item is fixed or dropped with a reason.

1. The playlist's row state is unnamed tuples in egui memory. `rows` is one function of about 500 lines that reads and writes six temp values by hand, among them `(f32, f32, f32)`, `(usize, usize, f64, u64)` and `(usize, u64)`, each with its own rule for when it is stale. The cost is locality: the types are spelled out again in tests, a changed tuple makes `get_temp` miss silently instead of failing to compile, and the magnified row is mixed into painting while the removal effect has its own module.
   - Where: src/ui/playlist_panel.rs:530, src/ui/playlist_panel.rs:533, src/ui/playlist_panel.rs:586, src/ui/playlist_panel.rs:669, src/ui/playlist_panel.rs:698, src/ui/playlist_panel.rs:805
   - Done when: the values kept between frames for a list have named types, and the rules that end the magnifier and the kept row can be tested without painting a frame.

2. The LED toggle width is computed in two modules. `toggle_w` repeats the font and the 20-point padding of `widgets::led_toggle_width`, which `eq_panel` already calls. A change to the button would put the shuffle and repeat toggles in the wrong place.
   - Where: src/ui/main_panel.rs:713, src/ui/widgets.rs:504
   - Done when: `main_panel` has no width formula of its own for a toggle.

3. A tab click repeats the playlist switch of the key. a click on a tab writes `app.active` and marks the config itself, as the Ctrl+PgDn action does, and the rename prompt is prefilled in two places. Old finding, still shown: a later side effect of switching lists would have to be added twice.
   - Where: src/ui/playlist_panel.rs:318, src/app/mod.rs:1067, src/ui/playlist_panel.rs:330, src/ui/playlist_panel.rs:1364
   - Done when: `app.active` is assigned for a user's switch in one function.

4. A general process runner lives in the font module. `proxy` calls `fonts::run_with_timeout` to run `gsettings`, so a reader of proxy code is sent to the font module.
   - Where: src/fonts.rs:63, src/proxy.rs:29
   - Done when: `proxy.rs` has no reference to `fonts`.

5. Messages raised from a dialog lie under it. messages are raised above the modal only for Downloads. "Report copied" and "Cover cache cleared" are painted under the dimmed backdrop of the dialog whose button was pressed, and File info works around it with its own "Copied" text (`info_dialog.rs:176`).
   - Where: src/ui/mod.rs:313, src/ui/tag_dialog.rs:553, src/ui/settings.rs:397
   - Done when: the answer to a button in any dialog is readable without closing that dialog.

6. Some dialog state outlives the dialog in egui memory. closing Settings removes three of its temp values but not `settings-font-check`. A font file that was refused and then replaced under the same path keeps its old warning until the text changes or the player restarts. Old finding, still shown.
   - Where: src/ui/settings.rs:715, src/ui/settings.rs:301
   - Done when: after the file at the typed path is replaced by a valid font, reopening Settings shows no warning.

7. Key names are written by hand in Settings and the jump dialog. the main panel, menus and About take key names from the binding tables through `key_of`, but the hints in Settings spell out Alt+V, the speed keys, Ctrl+S, Ctrl+D and Ctrl+0. The cost is locality: a changed binding leaves these texts wrong, and the test that guards the README and the man page does not see them.
   - Where: src/ui/settings.rs:429, src/ui/settings.rs:490, src/ui/settings.rs:521, src/ui/settings.rs:664, src/ui/settings.rs:763, src/ui/jump_dialog.rs:14
   - Done when: changing the binding of the sleep timer changes its hint in Settings without another edit.

8. The MIME list has no entry for WebM, MP4 video or Opus by name. the player opens `.webm` and `.mp4`, which the system types as `video/webm` and `video/mp4`, but neither is listed, so file managers do not offer khz-player for them. `.opus` works only because its type is a child of `audio/ogg`. A test keeps the two lists equal, but nothing compares them with `AUDIO_EXTENSIONS`. Old finding, still shown.
   - Where: khz-player.desktop:10, src/mpris.rs:171
   - Done when: every extension in `AUDIO_EXTENSIONS` maps to a listed type, or the omission of video types is stated beside the list.

9. Doc comments refer to a finished plan. both comments say "Slice 3" for MPRIS speed, which has long shipped and means nothing to a reader. Old finding, still shown.
   - Where: src/shortcuts.rs:85, src/app/playback.rs:370
   - Done when: a search for `Slice [0-9]` in `src/` finds nothing.

10. The width of an LED toggle is computed in two places. `toggle_w` copies `widgets::led_toggle_width` (src/ui/widgets.rs:500), including the font size and the 20 points of padding. If the button changes, the choice between words, symbols and the strip for SHUF and REP uses the old width.
   - Where: src/ui/main_panel.rs:709
   - Done when: only one function holds the font and padding of an LED toggle.
