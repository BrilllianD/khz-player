# Narrow main panel: SHUF covers the next and eject buttons

Seen at 183df83 in a headless box: window 560 pixels wide at scale 2 (280 points), as a narrow tile would be. SHUF and REP are placed from the right edge and are painted over the right end of the transport row, so next and eject are covered. At 560 points the row is fine.

Where: the transport row in `show`, `src/ui/main_panel.rs`.
Done when: at 280 points no transport button is covered; decide what gives way first.
Screenshot of the check was not kept in the repository; reproduce with a 280-point window.
