# Library: multi-select tracks and add them to the playlist at once

User wish from the 0.4.0 manual walkthrough (2026-12-17). The library panel (src/ui/library_panel.rs, Artist > Album > Track tree) adds one track, album or artist at a time. Wanted: select several rows (Ctrl+click toggles, Shift+click selects a range in tree order, Ctrl+A selects all visible), then add the selection to the playlist in one action (Enter / double click / context menu Add, plus Enqueue). Selection may mix tracks, albums and artists; the added order follows tree order. After 0.4.0.
