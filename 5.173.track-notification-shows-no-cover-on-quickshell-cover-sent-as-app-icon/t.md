# Track notification shows no cover on quickshell (cover sent as app_icon)

Found in the 0.4.0 manual walkthrough (2026-12-17, release build of a3ce464), check B9. The track-change notification appears but without the cover on Omarchy (notification server: quickshell 1.2, capabilities: persistence body body-markup body-hyperlinks actions icon-static).

Cause: src/mpris.rs notify() passes the cover as the app_icon argument (file:// URL). Test notifications sent with gdbus to this server: app_icon as file:// URL - no image; app_icon as plain path - no image; hint image-path = file:// URL - image shown; hint image-path = plain path - image shown.

Fix: send the cover in the image-path hint (file:// URL, per the Desktop Notifications spec image-path is the image, app_icon is the program icon); app_icon becomes the app icon name "khz-player" or empty. Test the hints map built for a cover and for no cover.
