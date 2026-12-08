# Settings modal grows past the window, content is off screen

Found in the 0.4.0 manual checks (2026-12-08, release build of 67a259b, window 798x1048 on Hyprland). Ctrl+P opens the Settings modal stretched over the full window height; the section list, the section content and the Close button are not visible, only an empty frame with a vertical line. Nothing can be clicked. Screenshot: /tmp/khz-sbx/settings.png.

Cause (egui 0.36.2 source, widgets/separator.rs): src/ui/settings.rs:64 calls ui.separator() inside ui.horizontal_top. In a horizontal layout the separator is vertical and takes ui.available_size_before_wrap().y, which in the modal's Area is about the whole screen height. The modal becomes taller than the window, Modal centres it, and its top and bottom land outside the window.

Fix idea: bound the vertical separator's height (for example to the section list height), or drop it. Add a test that the modal rect fits the window if a UI harness exists.

Blocks manual checks that use Settings: 0.4.0 checks 1, 6, 7, 10, 11, 13, 14 and the Part C video toggle.
